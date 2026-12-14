//! E-AC-3 比特流头、CRC、时间片分组与帧/块语法解析（移植自 PR #18 `vendor/apple-spatial/audio/eac3/`）。

use crate::{fail, ErrorKind, Result};

pub const SAMPLES_PER_BLOCK: usize = 256;
pub const SPECTRAL_BINS: usize = 256;
pub const BLOCKS_PER_AHT_FRAME: usize = 6;
pub const HEADER_BYTES: usize = 7;
pub const SYNC_WORD: u32 = 0x0b77;

/// AudioCodecs `afm_expstrtab`（32 种 6 块帧级指数复用策略）。
pub const FRAME_EXPONENT_STRATEGIES: [[u32; 6]; 32] = [
    [1, 0, 0, 0, 0, 0], [1, 0, 0, 0, 0, 3], [1, 0, 0, 0, 2, 0], [1, 0, 0, 0, 3, 3],
    [2, 0, 0, 2, 0, 0], [2, 0, 0, 2, 0, 3], [2, 0, 0, 3, 2, 0], [2, 0, 0, 3, 3, 3],
    [2, 0, 1, 0, 0, 0], [2, 0, 2, 0, 0, 3], [2, 0, 2, 0, 2, 0], [2, 0, 2, 0, 3, 3],
    [2, 0, 3, 2, 0, 0], [2, 0, 3, 2, 0, 3], [2, 0, 3, 3, 2, 0], [2, 0, 3, 3, 3, 3],
    [3, 1, 0, 0, 0, 0], [3, 1, 0, 0, 0, 3], [3, 2, 0, 0, 2, 0], [3, 2, 0, 0, 3, 3],
    [3, 2, 0, 2, 0, 0], [3, 2, 0, 2, 0, 3], [3, 2, 0, 3, 2, 0], [3, 2, 0, 3, 3, 3],
    [3, 3, 1, 0, 0, 0], [3, 3, 2, 0, 0, 3], [3, 3, 2, 0, 2, 0], [3, 3, 2, 0, 3, 3],
    [3, 3, 3, 2, 0, 0], [3, 3, 3, 2, 0, 3], [3, 3, 3, 3, 2, 0], [3, 3, 3, 3, 3, 3],
];

pub const REMATRIX_BOUNDARIES: [i32; 5] = [13, 25, 37, 61, 253];
pub const SPECTRAL_EXTENSION_BOUNDARIES: [i32; 18] = [
    25, 37, 49, 61, 73, 85, 97, 109, 121, 133, 145, 157, 169, 181, 193, 205, 217, 229,
];

/// 网络字节序 MSB 优先的比特读取器。
pub struct BitReader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(bytes: &'a [u8], offset: usize) -> Result<Self> {
        if offset.div_ceil(8) > bytes.len() {
            return fail(ErrorKind::BitstreamTruncated, "eac3", "E-AC-3 bit offset out of range");
        }
        Ok(Self { bytes, position: offset })
    }

    #[inline]
    pub fn position(&self) -> usize {
        self.position
    }

    #[inline]
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    #[inline]
    pub fn skip(&mut self, count: usize) -> Result<()> {
        if count > self.bytes.len() * 8 - self.position {
            return fail(ErrorKind::BitstreamTruncated, "eac3", "Truncated E-AC-3 syntax");
        }
        self.position += count;
        Ok(())
    }

    #[inline]
    pub fn read(&mut self, mut count: u32) -> Result<u32> {
        let need = count as usize;
        if count > 32 || need > self.bytes.len() * 8 - self.position {
            return fail(ErrorKind::BitstreamTruncated, "eac3", "Truncated E-AC-3 syntax");
        }
        let mut value = 0u32;
        while count > 0 {
            let bit = ((self.bytes[self.position >> 3] >> (7 - (self.position & 7))) & 1) as u32;
            value = (value << 1) | bit;
            self.position += 1;
            count -= 1;
        }
        Ok(value)
    }
}

/// 预计算 CRC-16/AC-3（多项式 0x8005）查找表。
const fn make_crc_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut value = (i as u32) << 8;
        let mut b = 0;
        while b < 8 {
            value = ((value << 1) ^ if (value & 0x8000) != 0 { 0x8005 } else { 0 }) & 0xffff;
            b += 1;
        }
        table[i] = value as u16;
        i += 1;
    }
    table
}

const FRAME_CRC_TABLE: [u16; 256] = make_crc_table();

/// E-AC-3 正向 CRC-16（输入必须为偶数个字节）。
pub fn forward_crc(bytes: &[u8]) -> Result<u16> {
    if !bytes.len().is_multiple_of(2) {
        return fail(ErrorKind::InvalidArgument, "eac3", "CRC input must contain complete words");
    }
    let mut crc = 0u16;
    for &byte in bytes {
        crc = (((crc as u32) << 8) as u16 | u16::from(byte)) ^ FRAME_CRC_TABLE[(crc >> 8) as usize];
    }
    Ok(crc)
}

/// 校验单个完整 E-AC-3 syncframe 的帧长与尾部 CRC-16（跳过 2 字节同步字）。
pub fn verify_frame_crc(bytes: &[u8]) -> bool {
    if bytes.len() < 6 || !bytes.len().is_multiple_of(2) || bytes[0] != 0x0b || bytes[1] != 0x77 {
        return false;
    }
    let expected = 2 * (1 + (((bytes[2] & 7) as usize) * 256 + bytes[3] as usize));
    bytes.len() == expected && forward_crc(&bytes[2..]).is_ok_and(|c| c == 0)
}

/// 轻量 syncinfo 头（用于帧切分与时间片归组）。
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameHeader {
    pub stream_type: u32,
    pub substream: u32,
    pub bytes: usize,
    pub sample_rate: u32,
    pub blocks: u32,
    pub channel_mode: u32,
    pub bitstream_id: u32,
    pub lfe: bool,
}

impl FrameHeader {
    #[inline]
    pub fn samples(&self) -> usize {
        self.blocks as usize * SAMPLES_PER_BLOCK
    }
}

/// 解析 E-AC-3 syncinfo 头（不解析尾数或 EMDF）。
pub fn parse_frame_header(data: &[u8]) -> Result<FrameHeader> {
    if data.len() < HEADER_BYTES {
        return fail(ErrorKind::Eac3Syncframe, "eac3", "Truncated E-AC-3 sync header");
    }
    let mut bits = BitReader::new(&data[..HEADER_BYTES], 0)?;
    if bits.read(16)? != SYNC_WORD {
        return fail(ErrorKind::Eac3Syncframe, "eac3", "Missing E-AC-3 syncword");
    }
    let stream_type = bits.read(2)?;
    let substream = bits.read(3)?;
    let bytes = 2 * (bits.read(11)? as usize + 1);
    if stream_type == 3 || bytes < HEADER_BYTES {
        return fail(ErrorKind::Eac3Syncframe, "eac3", "Invalid E-AC-3 frame header");
    }
    const RATES: [u32; 3] = [48000, 44100, 32000];
    const BLOCKS: [u32; 4] = [1, 2, 3, 6];
    let rate = bits.read(2)? as usize;
    let code = bits.read(2)? as usize;
    let (sample_rate, blocks) = if rate == 3 {
        if code == 3 {
            return fail(ErrorKind::Eac3Syncframe, "eac3", "Reserved E-AC-3 sample rate");
        }
        (RATES[code] / 2, 6)
    } else {
        (RATES[rate], BLOCKS[code])
    };
    let channel_mode = bits.read(3)?;
    let lfe = bits.read(1)? != 0;
    let bitstream_id = bits.read(5)?;
    if !(11..=16).contains(&bitstream_id) {
        return fail(ErrorKind::Eac3Syncframe, "eac3", "Frame is not supported E-AC-3");
    }
    Ok(FrameHeader {
        stream_type,
        substream,
        bytes,
        sample_rate,
        blocks,
        channel_mode,
        bitstream_id,
        lfe,
    })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HeaderBitRange {
    pub start: usize,
    pub count: usize,
}

/// 完整 E-AC-3 BSI 头（对齐 `bsid_unp`）。
#[derive(Clone, Debug)]
pub struct BitstreamHeader {
    pub stream_type: u32,
    pub substream: u32,
    pub frame_words: usize,
    pub sample_rate_code: u32,
    pub block_code: u32,
    pub blocks: usize,
    pub audio_coding_mode: usize,
    pub channels: usize,
    pub programs: usize,
    pub bitstream_id: u32,
    pub lfe: bool,
    pub channel_map_present: bool,
    pub mixing_metadata: bool,
    pub information_metadata: bool,
    pub channel_map: u16,
    pub preferred_downmix: u32,
    pub dialogue: [u32; 2],
    pub compression: [u32; 2],
    pub program_scale: [u32; 2],
    pub pan_direction: [u32; 2],
    pub pan_reserved: [u32; 2],
    pub compression_present: [bool; 2],
    pub program_scale_present: [bool; 2],
    pub pan_present: [bool; 2],
    pub production_present: [bool; 2],
    pub production_mix_level: [u32; 2],
    pub production_room: [u32; 2],
    pub production_converter: [u32; 2],
    pub center_ltrt: u32,
    pub center_loro: u32,
    pub surround_ltrt: u32,
    pub surround_loro: u32,
    pub lfe_mix_level: u32,
    pub lfe_mix_present: bool,
    pub external_scale_present: bool,
    pub mix_configuration_present: bool,
    pub external_scale: u32,
    pub mix_definition: u32,
    pub bitstream_mode: u32,
    pub surround_mode: u32,
    pub headphone_mode: u32,
    pub surround_ex_mode: u32,
    pub copyright: bool,
    pub original: bool,
    pub source_sample_rate: bool,
    pub converter_sync: bool,
    pub original_size_present: bool,
    pub original_size_code: u32,
    pub block_mix_present: [bool; 6],
    pub block_mix: [u32; 6],
    pub mix_definition_data: HeaderBitRange,
    pub additional_data: HeaderBitRange,
    pub information_syntax: HeaderBitRange,
    pub additional_syntax: HeaderBitRange,
}

impl Default for BitstreamHeader {
    fn default() -> Self {
        Self {
            stream_type: 0,
            substream: 0,
            frame_words: 0,
            sample_rate_code: 0,
            block_code: 0,
            blocks: 0,
            audio_coding_mode: 0,
            channels: 0,
            programs: 0,
            bitstream_id: 0,
            lfe: false,
            channel_map_present: false,
            mixing_metadata: false,
            information_metadata: false,
            channel_map: 0,
            preferred_downmix: 0,
            dialogue: [0; 2],
            compression: [0; 2],
            program_scale: [0; 2],
            pan_direction: [0; 2],
            pan_reserved: [0; 2],
            compression_present: [false; 2],
            program_scale_present: [false; 2],
            pan_present: [false; 2],
            production_present: [false; 2],
            production_mix_level: [0; 2],
            production_room: [0; 2],
            production_converter: [0; 2],
            center_ltrt: 4,
            center_loro: 4,
            surround_ltrt: 4,
            surround_loro: 4,
            lfe_mix_level: 10,
            lfe_mix_present: false,
            external_scale_present: false,
            mix_configuration_present: false,
            external_scale: 0,
            mix_definition: 0,
            bitstream_mode: 0,
            surround_mode: 0,
            headphone_mode: 0,
            surround_ex_mode: 0,
            copyright: true,
            original: true,
            source_sample_rate: false,
            converter_sync: true,
            original_size_present: false,
            original_size_code: 0,
            block_mix_present: [false; 6],
            block_mix: [0; 6],
            mix_definition_data: HeaderBitRange::default(),
            additional_data: HeaderBitRange::default(),
            information_syntax: HeaderBitRange::default(),
            additional_syntax: HeaderBitRange::default(),
        }
    }
}

/// 解析 E-AC-3 BSI 头，返回 0 或原版错误码（1537/1540/1541）。
pub fn unpack_bitstream_header(bits: &mut BitReader<'_>, h: &mut BitstreamHeader) -> Result<u32> {
    *h = BitstreamHeader::default();
    if bits.read(16)? != SYNC_WORD {
        return Ok(1537);
    }
    h.stream_type = bits.read(2)?;
    h.substream = bits.read(3)?;
    h.frame_words = bits.read(11)? as usize + 1;
    h.sample_rate_code = bits.read(2)?;
    if h.sample_rate_code == 3 {
        return Ok(1541);
    }
    h.block_code = bits.read(2)?;
    h.blocks = [1, 2, 3, 6][h.block_code as usize];
    h.audio_coding_mode = bits.read(3)? as usize;
    h.lfe = bits.read(1)? != 0;
    h.channels = [2, 1, 2, 3, 3, 4, 4, 5][h.audio_coding_mode];
    h.programs = if h.audio_coding_mode != 0 { 1 } else { 2 };
    h.bitstream_id = bits.read(5)?;
    if !(11..=16).contains(&h.bitstream_id) {
        return Ok(1540);
    }
    for p in 0..h.programs {
        h.dialogue[p] = bits.read(5)?;
        h.compression_present[p] = bits.read(1)? != 0;
        if h.compression_present[p] {
            h.compression[p] = bits.read(8)? << 8;
        }
    }
    if h.stream_type == 1 {
        h.channel_map_present = bits.read(1)? != 0;
        if h.channel_map_present {
            h.channel_map = bits.read(16)? as u16;
        } else {
            const DEFAULT_MAP: [u16; 8] = [0xa000, 0x4000, 0xa000, 0xe000, 0xb000, 0xf000, 0xb800, 0xf800];
            h.channel_map = DEFAULT_MAP[h.audio_coding_mode] | u16::from(h.lfe);
        }
    }
    h.mixing_metadata = bits.read(1)? != 0;
    if h.mixing_metadata {
        if h.audio_coding_mode >= 3 {
            h.preferred_downmix = bits.read(2)?;
            if (h.audio_coding_mode & 1) != 0 {
                h.center_ltrt = bits.read(3)?;
                h.center_loro = bits.read(3)?;
            }
            if (h.audio_coding_mode & 4) != 0 {
                h.surround_ltrt = bits.read(3)?.max(3);
                h.surround_loro = bits.read(3)?.max(3);
            }
        }
        if h.lfe {
            h.lfe_mix_present = bits.read(1)? != 0;
            if h.lfe_mix_present {
                h.lfe_mix_level = bits.read(5)?;
            }
        }
        if h.stream_type == 0 {
            for p in 0..h.programs {
                h.program_scale_present[p] = bits.read(1)? != 0;
                h.program_scale[p] = if h.program_scale_present[p] { bits.read(6)? } else { 51 };
            }
            h.external_scale_present = bits.read(1)? != 0;
            h.external_scale = if h.external_scale_present { bits.read(6)? } else { 51 };
            h.mix_definition = bits.read(2)?;
            let count = match h.mix_definition {
                1 => 5,
                2 => 12,
                3 => (bits.read(5)? as usize + 2) * 8,
                _ => 0,
            };
            h.mix_definition_data = HeaderBitRange { start: bits.position(), count };
            bits.skip(count)?;
            if h.audio_coding_mode < 2 {
                for p in 0..h.programs {
                    h.pan_present[p] = bits.read(1)? != 0;
                    if h.pan_present[p] {
                        h.pan_direction[p] = bits.read(8)?;
                        h.pan_reserved[p] = bits.read(6)?;
                    }
                }
            }
            h.mix_configuration_present = bits.read(1)? != 0;
            if h.mix_configuration_present {
                for b in 0..h.blocks {
                    h.block_mix_present[b] = h.blocks == 1 || bits.read(1)? != 0;
                    if h.block_mix_present[b] {
                        h.block_mix[b] = bits.read(5)?;
                    }
                }
            }
        }
    }
    h.information_syntax.start = bits.position();
    h.information_metadata = bits.read(1)? != 0;
    if h.information_metadata {
        h.bitstream_mode = bits.read(3)?;
        h.copyright = bits.read(1)? != 0;
        h.original = bits.read(1)? != 0;
        if h.audio_coding_mode == 2 {
            h.surround_mode = bits.read(2)?;
            h.headphone_mode = bits.read(2)?;
        }
        if h.audio_coding_mode >= 6 {
            h.surround_ex_mode = bits.read(2)?;
        }
        for p in 0..h.programs {
            h.production_present[p] = bits.read(1)? != 0;
            if h.production_present[p] {
                h.production_mix_level[p] = bits.read(5)?;
                h.production_room[p] = bits.read(2)?;
                h.production_converter[p] = bits.read(1)?;
            }
        }
        h.source_sample_rate = bits.read(1)? != 0;
    }
    h.information_syntax.count = bits.position() - h.information_syntax.start;
    if h.stream_type == 0 && h.blocks != 6 {
        h.converter_sync = bits.read(1)? != 0;
    }
    if h.stream_type == 2 {
        h.original_size_present = h.blocks == 6 || bits.read(1)? != 0;
        if h.original_size_present {
            h.original_size_code = bits.read(6)?;
        }
    }
    h.additional_syntax.start = bits.position();
    if bits.read(1)? != 0 {
        let count = (bits.read(6)? as usize + 1) * 8;
        h.additional_data = HeaderBitRange { start: bits.position(), count };
        bits.skip(count)?;
    }
    h.additional_syntax.count = bits.position() - h.additional_syntax.start;
    Ok(0)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CouplingCoordinate {
    pub exponent: i16,
    pub mantissa: i16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CouplingCoordinateChannel {
    pub participating: bool,
    pub new_coordinates: bool,
    pub coordinates: [CouplingCoordinate; 18],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CouplingCoordinateState {
    pub coupling: bool,
    pub start_band: usize,
    pub end_band: usize,
    pub master: u32,
    pub joined: [i16; 18],
    pub channels: [CouplingCoordinateChannel; 6],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SpectralExtensionConfig {
    pub enabled: bool,
    pub new_coordinates: bool,
    pub notch: bool,
    pub source_band: usize,
    pub start_band: usize,
    pub end_band: usize,
    pub end_code: usize,
    pub notch_code: usize,
    pub band_count: usize,
    pub blend: i16,
    pub band_sizes: [usize; 15],
    pub coordinates: [CouplingCoordinate; 15],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BlockPrefixConfig {
    pub block: usize,
    pub audio_coding_mode: usize,
    pub channels: usize,
    pub programs: usize,
    pub block_switch_syntax: bool,
    pub dither_syntax: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BlockPrefixState {
    pub short_blocks: [bool; 5],
    pub dither: [bool; 5],
    pub first_spx_coordinates: [bool; 5],
    pub dynamic_range_present: [bool; 2],
    pub dynamic_range: [i16; 2],
    pub new_spx_strategy: bool,
    pub spx_enabled: bool,
    pub new_spx_band_structure: bool,
    pub source_band: usize,
    pub start_code: usize,
    pub end_code: usize,
    pub start_band: usize,
    pub end_band: usize,
    pub band_count: usize,
    pub joined: [bool; 17],
    pub band_sizes: [usize; 15],
    pub coordinate_master: [u32; 5],
    pub spx: [SpectralExtensionConfig; 5],
}

pub fn unpack_block_prefix(
    bits: &mut BitReader<'_>,
    config: &BlockPrefixConfig,
    state: &mut BlockPrefixState,
    previous: &BlockPrefixState,
) -> Result<i32> {
    if config.block >= 6
        || config.channels == 0
        || config.channels > 5
        || config.programs == 0
        || config.programs > 2
        || config.audio_coding_mode > 7
    {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid E-AC-3 block prefix configuration");
    }
    if config.block_switch_syntax {
        for ch in 0..config.channels {
            state.short_blocks[ch] = bits.read(1)? != 0;
        }
    }
    if config.dither_syntax {
        for ch in 0..config.channels {
            state.dither[ch] = bits.read(1)? != 0;
        }
    }
    for p in 0..config.programs {
        state.dynamic_range_present[p] = bits.read(1)? != 0;
        if state.dynamic_range_present[p] {
            let value = bits.read(8)? as i32;
            state.dynamic_range[p] = ((if value >= 128 { value - 256 } else { value }) * 128) as i16;
        }
    }
    state.new_spx_strategy = config.block == 0 || bits.read(1)? != 0;
    if state.new_spx_strategy {
        state.spx_enabled = bits.read(1)? != 0;
        if state.spx_enabled {
            if config.audio_coding_mode == 1 {
                state.spx[0].enabled = true;
            } else {
                for ch in 0..config.channels {
                    state.spx[ch].enabled = bits.read(1)? != 0;
                }
            }
            const BEGIN_MAP: [usize; 8] = [2, 3, 4, 5, 6, 7, 9, 11];
            const END_MAP: [usize; 8] = [5, 6, 7, 9, 11, 13, 15, 17];
            state.source_band = bits.read(2)? as usize;
            state.start_code = bits.read(3)? as usize;
            state.start_band = BEGIN_MAP[state.start_code];
            state.end_code = bits.read(3)? as usize;
            state.end_band = END_MAP[state.end_code];
            if state.source_band >= state.start_band || state.start_band >= state.end_band {
                return Ok(6401);
            }
            state.new_spx_band_structure = bits.read(1)? != 0;
            if state.new_spx_band_structure {
                for b in (state.start_band + 1)..state.end_band {
                    state.joined[b] = bits.read(1)? != 0;
                }
            }
            state.band_count = 1;
            state.band_sizes[0] = 1;
            for b in (state.start_band + 1)..state.end_band {
                if state.joined[b] {
                    state.band_sizes[state.band_count - 1] += 1;
                } else {
                    state.band_sizes[state.band_count] = 1;
                    state.band_count += 1;
                }
            }
        } else {
            for ch in 0..config.channels {
                state.spx[ch].enabled = false;
                state.first_spx_coordinates[ch] = true;
            }
        }
    }
    if !state.spx_enabled {
        return Ok(0);
    }
    if state.start_band >= state.end_band || state.end_band > 17 || state.band_count > 15 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid retained SPX strategy");
    }
    for ch in 0..config.channels {
        let spx = &mut state.spx[ch];
        if !spx.enabled {
            state.first_spx_coordinates[ch] = true;
            continue;
        }
        if state.first_spx_coordinates[ch] {
            spx.new_coordinates = true;
            state.first_spx_coordinates[ch] = false;
        } else {
            spx.new_coordinates = bits.read(1)? != 0;
        }
        if spx.new_coordinates {
            spx.blend = (bits.read(5)? * 1024) as i16;
            state.coordinate_master[ch] = 3 * bits.read(2)?;
            for b in 0..state.band_count {
                let exponent = bits.read(4)?;
                let mantissa = bits.read(2)?;
                spx.coordinates[b] = CouplingCoordinate {
                    exponent: (state.coordinate_master[ch] + exponent) as i16,
                    mantissa: if exponent == 15 {
                        (mantissa * 8192) as i16
                    } else {
                        (16384 + mantissa * 4096) as i16
                    },
                };
            }
        } else {
            if state.start_band != previous.start_band || state.end_band != previous.end_band {
                return Ok(4111);
            }
            for b in state.start_band..state.end_band {
                if state.joined[b] != previous.joined[b] {
                    return Ok(4111);
                }
            }
        }
        spx.source_band = state.source_band;
        spx.start_band = state.start_band;
        spx.end_band = state.end_band;
        spx.end_code = state.end_code;
        spx.band_count = state.band_count;
        spx.band_sizes = state.band_sizes;
    }
    Ok(0)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CouplingStrategyState {
    pub ordinary: CouplingCoordinateState,
    pub new_strategy: bool,
    pub enhanced: bool,
    pub phase_flags: bool,
    pub new_band_structure: bool,
    pub new_enhanced_band_structure: bool,
    pub start_bin: usize,
    pub end_bin: usize,
    pub start_code: usize,
    pub end_code: usize,
    pub allocation_start_band: usize,
    pub first_channel: i32,
    pub first_coordinates: [bool; 5],
    pub first_leak: bool,
    pub enhanced_start_code: usize,
    pub enhanced_end_code: usize,
    pub enhanced_start_band: usize,
    pub enhanced_end_band: usize,
    pub enhanced_band_count: usize,
    pub enhanced_joined: [bool; 22],
    pub enhanced_boundaries: [usize; 23],
}

pub fn unpack_coupling_strategy(
    bits: &mut BitReader<'_>,
    audio_coding_mode: usize,
    channels: usize,
    new_strategy: bool,
    in_use: bool,
    spx: &BlockPrefixState,
    s: &mut CouplingStrategyState,
) -> Result<i32> {
    if audio_coding_mode > 7 || channels == 0 || channels > 5 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid coupling strategy channel configuration");
    }
    s.new_strategy = new_strategy;
    s.ordinary.coupling = in_use;
    if !new_strategy {
        return Ok(0);
    }
    if !in_use {
        for ch in 0..channels {
            s.ordinary.channels[ch].participating = false;
            s.first_coordinates[ch] = true;
        }
        s.first_leak = true;
        s.phase_flags = false;
        s.first_channel = 0;
        return Ok(0);
    }
    s.enhanced = bits.read(1)? != 0;
    if audio_coding_mode == 0 {
        return Ok(4098);
    }
    if audio_coding_mode < 3 {
        s.ordinary.channels[0].participating = true;
        s.ordinary.channels[1].participating = true;
    } else {
        let mut count = 0usize;
        for ch in 0..channels {
            s.ordinary.channels[ch].participating = bits.read(1)? != 0;
            if s.ordinary.channels[ch].participating {
                count += 1;
            }
        }
        if count < 2 {
            return Ok(4110);
        }
    }
    for ch in 0..channels {
        if s.ordinary.channels[ch].participating {
            s.first_channel = ch as i32;
            break;
        }
    }
    if !s.enhanced {
        const ALLOC_BAND: [usize; 16] = [31, 35, 37, 39, 41, 42, 43, 44, 45, 45, 46, 46, 47, 47, 48, 48];
        s.phase_flags = audio_coding_mode == 2 && bits.read(1)? != 0;
        s.start_code = bits.read(4)? as usize;
        s.ordinary.start_band = s.start_code;
        if spx.spx_enabled {
            if spx.start_band == 0 {
                return fail(ErrorKind::InvalidArgument, "eac3", "Invalid SPX start for coupling");
            }
            s.ordinary.end_band = spx.start_band - 1;
        } else {
            s.end_code = bits.read(4)? as usize;
            s.ordinary.end_band = s.end_code + 3;
        }
        if s.ordinary.start_band > s.ordinary.end_band {
            return Ok(4109);
        }
        s.start_bin = 12 * s.ordinary.start_band + 37;
        s.end_bin = 12 * s.ordinary.end_band + 37;
        s.allocation_start_band = ALLOC_BAND[s.start_code];
        s.new_band_structure = bits.read(1)? != 0;
        s.ordinary.joined[s.ordinary.start_band] = 0;
        if s.new_band_structure {
            for b in (s.ordinary.start_band + 1)..s.ordinary.end_band {
                s.ordinary.joined[b] = bits.read(1)? as i16;
            }
        }
        return Ok(0);
    }
    const START_MAP: [usize; 16] = [0, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 18, 20];
    const BIN_MAP: [usize; 23] = [
        13, 19, 25, 31, 37, 49, 61, 73, 85, 97, 109, 121, 133, 145, 157, 169, 181, 193, 205, 217, 229, 241, 253,
    ];
    const ALLOC_BAND_E: [usize; 16] = [13, 25, 31, 35, 37, 39, 41, 42, 43, 44, 45, 45, 46, 47, 48, 49];
    s.enhanced_start_code = bits.read(4)? as usize;
    s.enhanced_start_band = START_MAP[s.enhanced_start_code];
    if spx.spx_enabled {
        s.enhanced_end_band = if spx.start_code > 5 {
            2 * spx.start_code
        } else {
            spx.start_code + 5
        };
    } else {
        s.enhanced_end_code = bits.read(4)? as usize;
        s.enhanced_end_band = s.enhanced_end_code + 7;
    }
    s.new_enhanced_band_structure = bits.read(1)? != 0;
    s.enhanced_joined[s.enhanced_start_band] = false;
    if s.enhanced_end_band > 22 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid enhanced coupling end band");
    }
    if s.new_enhanced_band_structure {
        for b in (s.enhanced_start_band.max(8) + 1)..s.enhanced_end_band {
            s.enhanced_joined[b] = bits.read(1)? != 0;
        }
    }
    s.start_bin = BIN_MAP[s.enhanced_start_band];
    s.end_bin = BIN_MAP[s.enhanced_end_band];
    if s.start_bin > s.end_bin {
        return Ok(4109);
    }
    s.allocation_start_band = ALLOC_BAND_E[s.enhanced_start_code];
    s.enhanced_band_count = 0;
    for b in s.enhanced_start_band..s.enhanced_end_band {
        if !s.enhanced_joined[b] {
            s.enhanced_boundaries[s.enhanced_band_count] = BIN_MAP[b];
            s.enhanced_band_count += 1;
        }
    }
    s.enhanced_boundaries[s.enhanced_band_count] = BIN_MAP[s.enhanced_end_band];
    Ok(0)
}

pub fn unpack_coupling_coordinates(
    bits: &mut BitReader<'_>,
    block: usize,
    channel: usize,
    state: &mut CouplingCoordinateState,
    previous: Option<&CouplingCoordinateState>,
) -> Result<i32> {
    if channel >= state.channels.len() || state.start_band > state.end_band || state.end_band > 18 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid coupling coordinate range");
    }
    if state.channels[channel].new_coordinates {
        state.master = bits.read(2)?;
        let master_exponent = 3 * state.master;
        for band in state.start_band..state.end_band {
            if state.joined[band] != 0 {
                if band == 0 {
                    return fail(ErrorKind::InvalidArgument, "eac3", "Coupling band zero cannot join a previous band");
                }
                state.channels[channel].coordinates[band] = state.channels[channel].coordinates[band - 1];
            } else {
                let exponent = bits.read(4)?;
                let mantissa = bits.read(4)?;
                state.channels[channel].coordinates[band] = CouplingCoordinate {
                    exponent: (exponent + master_exponent) as i16,
                    mantissa: if exponent == 15 {
                        (mantissa << 11) as i16
                    } else {
                        ((mantissa << 10) | 0x4000) as i16
                    },
                };
            }
        }
        return Ok(0);
    }
    if let Some(prev) = previous {
        if block != 0
            && (prev.coupling || !state.coupling)
            && (prev.channels[channel].participating || !state.channels[channel].participating)
            && state.start_band == prev.start_band
            && state.end_band == prev.end_band
        {
            for band in state.start_band..state.end_band {
                if state.joined[band] != prev.joined[band] {
                    return Ok(-4099);
                }
            }
            return Ok(0);
        }
    }
    Ok(4108)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct EnhancedCouplingChannel {
    pub new_amplitudes: bool,
    pub new_angles: bool,
    pub decorrelate: bool,
    pub amplitudes: [u32; 22],
    pub angles: [u32; 22],
    pub chaos: [u32; 22],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CouplingMetadataState {
    pub strategy: CouplingStrategyState,
    pub phase: bool,
    pub enhanced_extension: bool,
    pub enhanced: [EnhancedCouplingChannel; 5],
}

pub fn unpack_coupling_phase(bits: &mut BitReader<'_>, state: &mut CouplingMetadataState) -> Result<()> {
    let s = &mut state.strategy;
    let c = &mut s.ordinary;
    if !s.phase_flags || (!c.channels[0].new_coordinates && !c.channels[1].new_coordinates) {
        return Ok(());
    }
    if c.start_band > c.end_band || c.end_band > 18 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid coupling phase bands");
    }
    for b in c.start_band..c.end_band {
        if c.joined[b] == 0 {
            state.phase = bits.read(1)? != 0;
        }
        let m = &mut c.channels[1].coordinates[b].mantissa;
        let magnitude = if *m < 0 { -i32::from(*m) } else { i32::from(*m) };
        *m = (if state.phase { -magnitude } else { magnitude }) as u16 as i16;
    }
    Ok(())
}

pub fn unpack_coupling_metadata(
    bits: &mut BitReader<'_>,
    block: usize,
    channels: usize,
    state: &mut CouplingMetadataState,
    previous: &CouplingMetadataState,
) -> Result<i32> {
    if block >= 6 || channels == 0 || channels > 5 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid coupling metadata configuration");
    }
    if !state.strategy.ordinary.coupling {
        return Ok(0);
    }
    if !state.strategy.enhanced {
        for ch in 0..channels {
            if !state.strategy.ordinary.channels[ch].participating {
                state.strategy.first_coordinates[ch] = true;
                continue;
            }
            if state.strategy.first_coordinates[ch] {
                state.strategy.ordinary.channels[ch].new_coordinates = true;
                state.strategy.first_coordinates[ch] = false;
            } else {
                state.strategy.ordinary.channels[ch].new_coordinates = bits.read(1)? != 0;
            }
            let status = unpack_coupling_coordinates(
                bits,
                block,
                ch,
                &mut state.strategy.ordinary,
                Some(&previous.strategy.ordinary),
            )?;
            if status > 0 {
                return Ok(status);
            }
        }
        unpack_coupling_phase(bits, state)?;
        return Ok(0);
    }
    let s = &mut state.strategy;
    if s.enhanced_band_count > 22 || s.enhanced_start_band > s.enhanced_end_band || s.enhanced_end_band > 22 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid enhanced coupling metadata bands");
    }
    s.first_channel = -1;
    state.enhanced_extension = bits.read(1)? != 0;
    let mut status = 0i32;
    for ch in 0..channels {
        if !state.strategy.ordinary.channels[ch].participating {
            state.strategy.first_coordinates[ch] = true;
            continue;
        }
        if state.strategy.first_channel < 0 {
            state.strategy.first_channel = ch as i32;
        }
        let following = (ch as i32) > state.strategy.first_channel;
        let e = &mut state.enhanced[ch];
        if state.strategy.first_coordinates[ch] {
            e.new_amplitudes = true;
            e.new_angles = following;
            state.strategy.first_coordinates[ch] = false;
        } else {
            e.new_amplitudes = bits.read(1)? != 0;
            e.new_angles = following && bits.read(1)? != 0;
        }
        let band_count = state.strategy.enhanced_band_count;
        if e.new_amplitudes {
            for b in 0..band_count {
                e.amplitudes[b] = bits.read(5)?;
            }
        }
        if e.new_angles {
            for b in 0..band_count {
                e.angles[b] = bits.read(6)?;
                e.chaos[b] = bits.read(3)?;
            }
        }
        if !e.new_amplitudes || (!e.new_angles && following) {
            let old = &previous.strategy;
            if state.strategy.enhanced_start_band != old.enhanced_start_band
                || state.strategy.enhanced_end_band != old.enhanced_end_band
            {
                return Ok(4112);
            }
            for b in state.strategy.enhanced_start_band..state.strategy.enhanced_end_band {
                if state.strategy.enhanced_joined[b] != old.enhanced_joined[b] {
                    status = -4098;
                }
            }
        }
        if following {
            e.decorrelate = bits.read(1)? != 0;
        } else {
            for b in 0..band_count {
                e.angles[b] = 0;
                e.chaos[b] = 0;
            }
            e.decorrelate = false;
        }
    }
    Ok(status)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RematrixState {
    pub new_strategy: i16,
    pub bands: [i16; 4],
    pub any: i16,
    pub count: i16,
}

pub fn unpack_rematrix_strategy(
    bits: &mut BitReader<'_>,
    block: i32,
    bitstream_id: i32,
    channel_mode: i32,
    coupling: bool,
    coupling_start: i32,
    spectral_extension: bool,
    spectral_extension_band: i32,
    previous_band_count: i16,
    state: &mut RematrixState,
) -> Result<i32> {
    if channel_mode != 2 {
        return Ok(0);
    }
    state.count = 0;
    if coupling || spectral_extension {
        if !coupling && !(0..18).contains(&spectral_extension_band) {
            return fail(ErrorKind::InvalidArgument, "eac3", "Invalid spectral extension band");
        }
        let stop = if coupling {
            coupling_start
        } else {
            SPECTRAL_EXTENSION_BOUNDARIES[spectral_extension_band as usize]
        };
        while state.count < 4 && REMATRIX_BOUNDARIES[state.count as usize] < stop {
            state.count += 1;
        }
    } else {
        state.count = 4;
    }
    state.new_strategy = if block == 0 && (11..=16).contains(&bitstream_id) {
        1
    } else {
        bits.read(1)? as i16
    };
    if state.new_strategy != 0 {
        state.any = 0;
        for i in 0..(state.count as usize) {
            state.bands[i] = bits.read(1)? as i16;
            state.any |= state.bands[i];
        }
        return Ok(0);
    }
    if block == 0 {
        return Ok(4099);
    }
    Ok(if state.count == previous_band_count { 0 } else { -4097 })
}

/// 打包指数在当前帧内的比特位置与解码参数。
#[derive(Clone, Copy, Debug, Default)]
pub struct PackedExponents {
    pub bit_offset: usize,
    pub factor: u32,
    pub groups: usize,
    pub coupling: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ChannelExponentState {
    pub strategy: u32,
    pub bandwidth_code: usize,
    pub exponent_end: usize,
    pub output_end: usize,
    pub gain_range: u32,
    pub effective_gain_range: u32,
    pub packed: PackedExponents,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BlockExponentState {
    pub coupling_strategy: u32,
    pub coupling_packed: PackedExponents,
    pub channels: [ChannelExponentState; 6],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameExponentConfig {
    pub block: usize,
    pub channels: usize,
    pub lfe: bool,
    pub explicit_strategies: bool,
    pub coupling_strategy: u32,
    pub coupling_frame_strategy: u32,
    pub lfe_strategy: u32,
    pub channel_strategies: [u32; 5],
    pub channel_frame_strategies: [u32; 5],
}

pub fn save_packed_exponents(
    bits: &mut BitReader<'_>,
    strategy: u32,
    start: usize,
    end: usize,
    coupling: bool,
    packed: &mut PackedExponents,
) -> Result<()> {
    if !(1..=3).contains(&strategy) || start > end || end > 256 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid packed exponent configuration");
    }
    let factor = 1u32 << (strategy - 1);
    let width = end - start;
    let group_width = 3 * factor as usize;
    let mut groups = width / group_width;
    if ((groups * group_width) as isize) < (width as isize) - 1 {
        groups += 1;
    }
    *packed = PackedExponents {
        bit_offset: bits.position(),
        factor,
        groups,
        coupling,
    };
    bits.skip(4 + 7 * groups)
}

pub fn check_exponent_strategies(
    config: &FrameExponentConfig,
    coupling: &CouplingStrategyState,
    previous_coupling: &CouplingStrategyState,
    state: &BlockExponentState,
    previous: &BlockExponentState,
) -> Result<i32> {
    if config.block >= 6 || config.channels == 0 || config.channels > 5 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid exponent strategy configuration");
    }
    for ch in 0..config.channels {
        if state.channels[ch].strategy == 0
            && (config.block == 0 || state.channels[ch].exponent_end != previous.channels[ch].exponent_end)
        {
            return Ok(4101);
        }
    }
    if config.lfe && state.channels[config.channels].strategy == 0 && config.block == 0 {
        return Ok(4102);
    }
    if !coupling.ordinary.coupling || state.coupling_strategy != 0 {
        return Ok(0);
    }
    if config.block != 0 && previous_coupling.ordinary.coupling {
        if coupling.enhanced {
            if previous_coupling.enhanced
                && coupling.enhanced_start_band == previous_coupling.enhanced_start_band
                && coupling.enhanced_end_band == previous_coupling.enhanced_end_band
            {
                return Ok(0);
            }
        } else if coupling.ordinary.start_band == previous_coupling.ordinary.start_band
            && coupling.ordinary.end_band == previous_coupling.ordinary.end_band
        {
            return Ok(0);
        }
    }
    Ok(4100)
}

pub fn unpack_exponent_strategies(
    bits: &mut BitReader<'_>,
    config: &FrameExponentConfig,
    spx: &BlockPrefixState,
    coupling: &CouplingStrategyState,
    state: &mut BlockExponentState,
) -> Result<i32> {
    if config.block >= 6 || config.channels == 0 || config.channels > 5 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid exponent strategy configuration");
    }
    let select = |direct: u32, frame: u32| -> Result<u32> {
        if config.explicit_strategies {
            if direct > 3 {
                return fail(ErrorKind::InvalidArgument, "eac3", "Invalid exponent strategy");
            }
            Ok(direct)
        } else {
            let idx = frame as usize;
            if idx >= FRAME_EXPONENT_STRATEGIES.len() {
                return fail(ErrorKind::InvalidArgument, "eac3", "Invalid frame exponent strategy");
            }
            Ok(FRAME_EXPONENT_STRATEGIES[idx][config.block])
        }
    };
    if coupling.ordinary.coupling {
        state.coupling_strategy = select(config.coupling_strategy, config.coupling_frame_strategy)?;
    }
    for ch in 0..config.channels {
        state.channels[ch].strategy = select(config.channel_strategies[ch], config.channel_frame_strategies[ch])?;
    }
    if config.lfe {
        state.channels[config.channels].strategy = config.lfe_strategy;
    }
    for ch in 0..config.channels {
        let c = &mut state.channels[ch];
        let coupled = coupling.ordinary.channels[ch].participating;
        if coupled {
            c.exponent_end = coupling.start_bin;
        } else if spx.spx[ch].enabled {
            c.exponent_end = 25 + 12 * spx.start_band;
        } else {
            if c.strategy != 0 {
                c.bandwidth_code = bits.read(6)? as usize;
                if c.bandwidth_code > 60 {
                    return Ok(4103);
                }
            }
            c.exponent_end = 3 * c.bandwidth_code + 73;
        }
        c.output_end = if spx.spx[ch].enabled {
            25 + 12 * spx.end_band
        } else if coupled {
            coupling.end_bin
        } else {
            c.exponent_end
        };
    }
    Ok(0)
}

pub fn save_block_exponents(
    bits: &mut BitReader<'_>,
    channels: usize,
    lfe: bool,
    rematrix: bool,
    coupling: &CouplingStrategyState,
    state: &mut BlockExponentState,
) -> Result<()> {
    if channels == 0 || channels > 5 || (rematrix && channels < 2) {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid packed exponent channels");
    }
    if coupling.ordinary.coupling && state.coupling_strategy != 0 {
        save_packed_exponents(
            bits,
            state.coupling_strategy,
            coupling.start_bin,
            coupling.end_bin,
            true,
            &mut state.coupling_packed,
        )?;
    }
    for ch in 0..channels {
        let c = &mut state.channels[ch];
        if c.strategy != 0 {
            save_packed_exponents(bits, c.strategy, 0, c.exponent_end, false, &mut c.packed)?;
            c.gain_range = bits.read(2)?;
        }
        c.effective_gain_range = c.gain_range;
    }
    if rematrix {
        let m = state.channels[0].gain_range.min(state.channels[1].gain_range);
        state.channels[0].effective_gain_range = m;
        state.channels[1].effective_gain_range = m;
    }
    if lfe {
        let c = &mut state.channels[channels];
        if c.strategy != 0 {
            save_packed_exponents(bits, c.strategy, 0, c.output_end, false, &mut c.packed)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BitAllocationDelta {
    pub offset: i16,
    pub length: i16,
    pub code: i16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BitAllocationSyntaxConfig {
    pub block: usize,
    pub channels: usize,
    pub snr_strategy: u32,
    pub frame_coarse_snr: u32,
    pub frame_fine_snr: u32,
    pub lfe: bool,
    pub coupling: bool,
    pub parameter_syntax: bool,
    pub fast_gain_syntax: bool,
    pub conversion_snr_syntax: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ChannelBitAllocationState {
    pub fast_gain: u32,
    pub fine_snr: u32,
    pub dirty: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BitAllocationSyntaxState {
    pub new_parameters: bool,
    pub new_snr: bool,
    pub slow_decay: u32,
    pub fast_decay: u32,
    pub slow_gain: u32,
    pub db_per_bit: u32,
    pub floor: u32,
    pub coarse_snr: u32,
    pub common_fine_snr: u32,
    pub new_fast_gain: bool,
    pub conversion_snr_present: bool,
    pub conversion_snr: u32,
    pub first_leak: bool,
    pub new_leak: bool,
    pub fast_leak: u32,
    pub slow_leak: u32,
    pub coupling: ChannelBitAllocationState,
    pub channels: [ChannelBitAllocationState; 6],
}

pub fn unpack_bit_allocation(
    bits: &mut BitReader<'_>,
    config: &BitAllocationSyntaxConfig,
    s: &mut BitAllocationSyntaxState,
) -> Result<i32> {
    if config.block >= 6 || config.channels == 0 || config.channels > 5 || config.snr_strategy > 3 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid bit allocation syntax configuration");
    }
    let total = config.channels + usize::from(config.lfe);
    if !config.parameter_syntax {
        s.new_parameters = config.block == 0;
        s.slow_decay = 2;
        s.fast_decay = 1;
        s.slow_gain = 1;
        s.db_per_bit = 2;
        s.floor = 7;
    } else {
        s.new_parameters = bits.read(1)? != 0;
        if config.block == 0 && !s.new_parameters {
            return Ok(4104);
        }
        if s.new_parameters {
            s.slow_decay = bits.read(2)?;
            s.fast_decay = bits.read(2)?;
            s.slow_gain = bits.read(2)?;
            s.db_per_bit = bits.read(2)?;
            s.floor = bits.read(3)?;
        }
    }
    if config.snr_strategy == 0 {
        s.coarse_snr = config.frame_coarse_snr;
        if config.coupling {
            s.coupling.fine_snr = config.frame_fine_snr;
        }
        for ch in 0..total {
            s.channels[ch].fine_snr = config.frame_fine_snr;
        }
    } else if config.snr_strategy <= 2 {
        s.new_snr = config.block == 0 || bits.read(1)? != 0;
        if s.new_snr {
            s.coarse_snr = bits.read(6)?;
            if config.snr_strategy == 1 {
                s.common_fine_snr = bits.read(4)?;
                s.coupling.fine_snr = s.common_fine_snr;
                for ch in 0..=config.channels {
                    s.channels[ch].fine_snr = s.common_fine_snr;
                }
            } else {
                if config.coupling {
                    s.coupling.fine_snr = bits.read(4)?;
                }
                for ch in 0..total {
                    s.channels[ch].fine_snr = bits.read(4)?;
                }
            }
        }
    }
    if config.fast_gain_syntax {
        s.new_fast_gain = bits.read(1)? != 0;
        if config.coupling {
            s.coupling.fast_gain = if s.new_fast_gain { bits.read(3)? } else { 4 };
        }
        for ch in 0..total {
            s.channels[ch].fast_gain = if s.new_fast_gain { bits.read(3)? } else { 4 };
        }
    }
    if config.conversion_snr_syntax {
        s.conversion_snr_present = bits.read(1)? != 0;
        if s.conversion_snr_present {
            s.conversion_snr = bits.read(10)?;
        }
    }
    if config.coupling {
        if s.first_leak {
            s.new_leak = true;
            s.first_leak = false;
        } else {
            s.new_leak = bits.read(1)? != 0;
        }
        if s.new_leak {
            s.fast_leak = 768 + 256 * bits.read(3)?;
            s.slow_leak = 768 + 256 * bits.read(3)?;
            s.coupling.dirty = true;
        }
    }
    if s.new_parameters || (config.snr_strategy != 0 && s.new_snr) || (config.fast_gain_syntax && s.new_fast_gain) {
        for ch in 0..total {
            s.channels[ch].dirty = true;
        }
        s.coupling.dirty = true;
    }
    Ok(0)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ChannelDeltaAllocation {
    pub strategy: u32,
    pub count: usize,
    pub segments: [BitAllocationDelta; 8],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DeltaAllocationState {
    pub present: bool,
    pub coupling: ChannelDeltaAllocation,
    pub channels: [ChannelDeltaAllocation; 5],
}

pub fn unpack_delta_allocation(
    bits: &mut BitReader<'_>,
    block: usize,
    channels: usize,
    coupling: bool,
    state: &mut DeltaAllocationState,
    allocation: &mut BitAllocationSyntaxState,
) -> Result<i32> {
    if block >= 6 || channels == 0 || channels > 5 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid delta allocation configuration");
    }
    state.present = bits.read(1)? != 0;
    if !state.present {
        if block == 0 {
            state.coupling.count = 0;
            for ch in 0..channels {
                state.channels[ch].count = 0;
            }
        }
        return Ok(0);
    }
    if coupling {
        state.coupling.strategy = bits.read(2)?;
    }
    for ch in 0..channels {
        state.channels[ch].strategy = bits.read(2)?;
    }
    let unpack_one = |bits: &mut BitReader<'_>,
                      c: &mut ChannelDeltaAllocation,
                      a: &mut ChannelBitAllocationState|
     -> Result<i32> {
        if c.strategy == 1 {
            c.count = bits.read(3)? as usize + 1;
            for i in 0..c.count {
                c.segments[i] = BitAllocationDelta {
                    offset: bits.read(5)? as i16,
                    length: bits.read(4)? as i16,
                    code: bits.read(3)? as i16,
                };
            }
            a.dirty = true;
        } else if c.strategy >= 2 {
            c.count = 0;
            a.dirty = true;
        } else if block == 0 {
            return Ok(4107);
        }
        Ok(0)
    };
    if coupling {
        let status = unpack_one(bits, &mut state.coupling, &mut allocation.coupling)?;
        if status != 0 {
            return Ok(status);
        }
    }
    for ch in 0..channels {
        let status = unpack_one(bits, &mut state.channels[ch], &mut allocation.channels[ch])?;
        if status != 0 {
            return Ok(status);
        }
    }
    Ok(0)
}

pub fn minimum_snr(channels: usize, lfe: bool, coupling: bool, s: &BitAllocationSyntaxState) -> Result<bool> {
    if channels == 0 || channels > 5 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid minimum-SNR channels");
    }
    let mut combined = s.coarse_snr;
    if coupling {
        combined |= s.coupling.fine_snr;
    }
    for ch in 0..(channels + usize::from(lfe)) {
        combined |= s.channels[ch].fine_snr;
    }
    Ok(combined == 0)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BlockSkipData {
    pub present: bool,
    pub byte_count: usize,
    pub syntax_start: usize,
    pub syntax_end: usize,
    pub payload_offset: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BlockSyntaxConfig {
    pub block: usize,
    pub audio_coding_mode: usize,
    pub channels: usize,
    pub programs: usize,
    pub bitstream_id: u32,
    pub lfe: bool,
    pub block_switch_syntax: bool,
    pub dither_syntax: bool,
    pub new_coupling_strategy: bool,
    pub coupling_in_use: bool,
    pub explicit_exponent_strategies: bool,
    pub coupling_exponent_strategy: u32,
    pub coupling_frame_exponent_strategy: u32,
    pub lfe_exponent_strategy: u32,
    pub channel_exponent_strategies: [u32; 5],
    pub channel_frame_exponent_strategies: [u32; 5],
    pub snr_strategy: u32,
    pub frame_coarse_snr: u32,
    pub frame_fine_snr: u32,
    pub allocation_parameter_syntax: bool,
    pub fast_gain_syntax: bool,
    pub conversion_snr_syntax: bool,
    pub delta_syntax: bool,
    pub skip_syntax: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BlockSyntaxState {
    pub prefix: BlockPrefixState,
    pub coupling: CouplingMetadataState,
    pub rematrix: RematrixState,
    pub exponents: BlockExponentState,
    pub allocation: BitAllocationSyntaxState,
    pub delta: DeltaAllocationState,
    pub minimum_snr: bool,
    pub skip: BlockSkipData,
}

pub fn unpack_block_syntax(
    bits: &mut BitReader<'_>,
    config: &BlockSyntaxConfig,
    state: &mut BlockSyntaxState,
    previous: &BlockSyntaxState,
) -> Result<i32> {
    let mut status = unpack_block_prefix(
        bits,
        &BlockPrefixConfig {
            block: config.block,
            audio_coding_mode: config.audio_coding_mode,
            channels: config.channels,
            programs: config.programs,
            block_switch_syntax: config.block_switch_syntax,
            dither_syntax: config.dither_syntax,
        },
        &mut state.prefix,
        &previous.prefix,
    )?;
    if status != 0 {
        return Ok(status);
    }
    status = unpack_coupling_strategy(
        bits,
        config.audio_coding_mode,
        config.channels,
        config.new_coupling_strategy,
        config.coupling_in_use,
        &state.prefix,
        &mut state.coupling.strategy,
    )?;
    if status != 0 {
        return Ok(status);
    }
    status = unpack_coupling_metadata(
        bits,
        config.block,
        config.channels,
        &mut state.coupling,
        &previous.coupling,
    )?;
    if status > 0 {
        return Ok(status);
    }
    let mut warning = status;
    let coupling_on = state.coupling.strategy.ordinary.coupling;
    let coupling_start = state.coupling.strategy.start_bin as i32;
    status = unpack_rematrix_strategy(
        bits,
        config.block as i32,
        config.bitstream_id as i32,
        config.audio_coding_mode as i32,
        coupling_on,
        coupling_start,
        state.prefix.spx_enabled,
        state.prefix.start_band as i32,
        previous.rematrix.count,
        &mut state.rematrix,
    )?;
    if status > 0 {
        return Ok(status);
    }
    if status != 0 {
        warning = status;
    }
    let exponent_config = FrameExponentConfig {
        block: config.block,
        channels: config.channels,
        lfe: config.lfe,
        explicit_strategies: config.explicit_exponent_strategies,
        coupling_strategy: config.coupling_exponent_strategy,
        coupling_frame_strategy: config.coupling_frame_exponent_strategy,
        lfe_strategy: config.lfe_exponent_strategy,
        channel_strategies: config.channel_exponent_strategies,
        channel_frame_strategies: config.channel_frame_exponent_strategies,
    };
    status = unpack_exponent_strategies(
        bits,
        &exponent_config,
        &state.prefix,
        &state.coupling.strategy,
        &mut state.exponents,
    )?;
    if status != 0 {
        return Ok(status);
    }
    status = check_exponent_strategies(
        &exponent_config,
        &state.coupling.strategy,
        &previous.coupling.strategy,
        &state.exponents,
        &previous.exponents,
    )?;
    if status != 0 {
        return Ok(status);
    }
    save_block_exponents(
        bits,
        config.channels,
        config.lfe,
        state.rematrix.any != 0,
        &state.coupling.strategy,
        &mut state.exponents,
    )?;
    state.allocation.first_leak = state.coupling.strategy.first_leak;
    status = unpack_bit_allocation(
        bits,
        &BitAllocationSyntaxConfig {
            block: config.block,
            channels: config.channels,
            snr_strategy: config.snr_strategy,
            frame_coarse_snr: config.frame_coarse_snr,
            frame_fine_snr: config.frame_fine_snr,
            lfe: config.lfe,
            coupling: coupling_on,
            parameter_syntax: config.allocation_parameter_syntax,
            fast_gain_syntax: config.fast_gain_syntax,
            conversion_snr_syntax: config.conversion_snr_syntax,
        },
        &mut state.allocation,
    )?;
    state.coupling.strategy.first_leak = state.allocation.first_leak;
    if status != 0 {
        return Ok(status);
    }
    state.minimum_snr = minimum_snr(config.channels, config.lfe, coupling_on, &state.allocation)?;
    if config.delta_syntax {
        status = unpack_delta_allocation(
            bits,
            config.block,
            config.channels,
            coupling_on,
            &mut state.delta,
            &mut state.allocation,
        )?;
        if status != 0 {
            return Ok(status);
        }
    }
    if config.skip_syntax {
        let skip = &mut state.skip;
        skip.syntax_start = bits.position();
        skip.present = bits.read(1)? != 0;
        if skip.present {
            skip.byte_count = bits.read(9)? as usize;
            skip.payload_offset = bits.position();
            bits.skip(8 * skip.byte_count)?;
        }
        skip.syntax_end = bits.position() - 1;
    }
    Ok(warning)
}

pub fn initialize_block_syntax(channels: usize, lfe: bool, s: &mut BlockSyntaxState) -> Result<()> {
    if channels == 0 || channels > 5 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid initial block channels");
    }
    s.rematrix.any = 0;
    s.rematrix.count = 0;
    s.prefix.dynamic_range = [0; 2];
    let c = &mut s.coupling.strategy;
    c.first_channel = 0;
    c.phase_flags = false;
    c.ordinary.joined = [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 1, 0, 1, 1, 1, 1, 1];
    s.delta.coupling.strategy = 2;
    s.delta.coupling.count = 0;
    s.allocation.coupling.fast_gain = 4;
    c.enhanced = false;
    c.enhanced_joined = [
        false, false, false, false, false, false, false, false, false, true, false,
        true, false, true, false, true, true, true, false, true, true, true,
    ];
    for ch in 0..(channels + usize::from(lfe)) {
        c.ordinary.channels[ch].participating = false;
        s.allocation.channels[ch].fast_gain = 4;
        if ch < 5 {
            s.prefix.short_blocks[ch] = false;
            s.prefix.dither[ch] = true;
            s.delta.channels[ch].strategy = 2;
            s.delta.channels[ch].count = 0;
        }
    }
    if lfe {
        let e = &mut s.exponents.channels[channels];
        e.output_end = 7;
        e.exponent_end = 7;
        e.gain_range = 0;
        e.effective_gain_range = 0;
        if channels < 5 {
            s.prefix.dither[channels] = false;
        }
    }
    s.skip = BlockSkipData::default();
    Ok(())
}

pub fn copy_block_syntax(
    channels: usize,
    lfe: bool,
    programs: usize,
    s: &BlockSyntaxState,
    d: &mut BlockSyntaxState,
) -> Result<()> {
    if channels == 0
        || channels > 5
        || programs == 0
        || programs > 2
        || !(0..=4).contains(&s.rematrix.count)
        || s.prefix.band_count > 15
        || s.coupling.strategy.enhanced_band_count > 22
    {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid retained block syntax");
    }
    d.rematrix.any = s.rematrix.any;
    d.rematrix.count = s.rematrix.count;
    let rcount = s.rematrix.count as usize;
    d.rematrix.bands[..rcount].copy_from_slice(&s.rematrix.bands[..rcount]);
    d.allocation.common_fine_snr = s.allocation.common_fine_snr;
    d.allocation.conversion_snr = s.allocation.conversion_snr;
    d.allocation.floor = s.allocation.floor;
    d.allocation.coarse_snr = s.allocation.coarse_snr;
    d.allocation.slow_decay = s.allocation.slow_decay;
    d.allocation.fast_decay = s.allocation.fast_decay;
    d.allocation.slow_gain = s.allocation.slow_gain;
    d.allocation.db_per_bit = s.allocation.db_per_bit;
    for p in 0..programs {
        d.prefix.dynamic_range[p] = s.prefix.dynamic_range[p];
    }
    let copy_alloc = |a: &ChannelBitAllocationState, b: &mut ChannelBitAllocationState| {
        b.fast_gain = a.fast_gain;
        b.fine_snr = a.fine_snr;
    };
    let copy_delta = |a: &ChannelDeltaAllocation, b: &mut ChannelDeltaAllocation| {
        b.strategy = a.strategy;
        b.count = a.count;
        if a.count != 0 {
            b.segments = a.segments;
        }
    };
    for ch in 0..(channels + usize::from(lfe)) {
        let out = &mut d.exponents.channels[ch];
        let inp = &s.exponents.channels[ch];
        out.output_end = inp.output_end;
        out.exponent_end = inp.exponent_end;
        out.bandwidth_code = inp.bandwidth_code;
        out.gain_range = inp.gain_range;
        out.effective_gain_range = inp.effective_gain_range;
        out.packed = inp.packed;
        d.coupling.strategy.ordinary.channels[ch] = s.coupling.strategy.ordinary.channels[ch];
        copy_alloc(&s.allocation.channels[ch], &mut d.allocation.channels[ch]);
        if ch < channels {
            d.prefix.short_blocks[ch] = s.prefix.short_blocks[ch];
            d.prefix.dither[ch] = s.prefix.dither[ch];
            copy_delta(&s.delta.channels[ch], &mut d.delta.channels[ch]);
        }
    }
    let dc = &mut d.coupling.strategy;
    let sc = &s.coupling.strategy;
    dc.ordinary.coupling = sc.ordinary.coupling;
    if sc.ordinary.coupling {
        dc.start_code = sc.start_code;
        dc.end_code = sc.end_code;
        dc.ordinary.start_band = sc.ordinary.start_band;
        dc.ordinary.end_band = sc.ordinary.end_band;
        dc.start_bin = sc.start_bin;
        dc.end_bin = sc.end_bin;
        d.allocation.slow_leak = s.allocation.slow_leak;
        d.allocation.fast_leak = s.allocation.fast_leak;
        dc.phase_flags = sc.phase_flags;
        dc.first_channel = sc.first_channel;
    }
    dc.ordinary.joined = sc.ordinary.joined;
    dc.allocation_start_band = sc.allocation_start_band;
    d.exponents.coupling_packed = s.exponents.coupling_packed;
    copy_alloc(&s.allocation.coupling, &mut d.allocation.coupling);
    copy_delta(&s.delta.coupling, &mut d.delta.coupling);
    dc.enhanced = sc.enhanced;
    if sc.enhanced {
        d.coupling.enhanced_extension = s.coupling.enhanced_extension;
        dc.enhanced_start_code = sc.enhanced_start_code;
        dc.enhanced_end_code = sc.enhanced_end_code;
        dc.enhanced_start_band = sc.enhanced_start_band;
        dc.enhanced_end_band = sc.enhanced_end_band;
        dc.enhanced_band_count = sc.enhanced_band_count;
        let ebc = sc.enhanced_band_count;
        dc.enhanced_boundaries[..=ebc].copy_from_slice(&sc.enhanced_boundaries[..=ebc]);
        for ch in 0..5 {
            let inp = &s.coupling.enhanced[ch];
            let out = &mut d.coupling.enhanced[ch];
            out.amplitudes[..ebc].copy_from_slice(&inp.amplitudes[..ebc]);
            out.angles[..ebc].copy_from_slice(&inp.angles[..ebc]);
            out.chaos[..ebc].copy_from_slice(&inp.chaos[..ebc]);
        }
    }
    dc.enhanced_joined = sc.enhanced_joined;
    d.prefix.spx_enabled = s.prefix.spx_enabled;
    if s.prefix.spx_enabled {
        d.prefix.source_band = s.prefix.source_band;
        d.prefix.start_code = s.prefix.start_code;
        d.prefix.end_code = s.prefix.end_code;
        d.prefix.new_spx_band_structure = s.prefix.new_spx_band_structure;
        d.prefix.start_band = s.prefix.start_band;
        d.prefix.end_band = s.prefix.end_band;
        d.prefix.band_count = s.prefix.band_count;
        let bc = s.prefix.band_count;
        d.prefix.band_sizes[..bc].copy_from_slice(&s.prefix.band_sizes[..bc]);
        for ch in 0..channels {
            let out = &mut d.prefix.spx[ch];
            let inp = &s.prefix.spx[ch];
            out.new_coordinates = inp.new_coordinates;
            out.blend = inp.blend;
            d.prefix.coordinate_master[ch] = s.prefix.coordinate_master[ch];
            out.coordinates[..bc].copy_from_slice(&inp.coordinates[..bc]);
            out.source_band = inp.source_band;
            out.start_band = inp.start_band;
            out.end_band = inp.end_band;
            out.end_code = inp.end_code;
            out.band_count = inp.band_count;
            out.band_sizes = inp.band_sizes;
        }
    }
    d.prefix.joined = s.prefix.joined;
    for ch in 0..channels {
        d.prefix.spx[ch].enabled = s.prefix.spx[ch].enabled;
    }
    d.prefix.first_spx_coordinates = s.prefix.first_spx_coordinates;
    d.coupling.strategy.first_coordinates = s.coupling.strategy.first_coordinates;
    d.coupling.strategy.first_leak = s.coupling.strategy.first_leak;
    d.allocation.first_leak = s.coupling.strategy.first_leak;
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameSyntaxConfig {
    pub blocks: usize,
    pub channels: usize,
    pub audio_coding_mode: usize,
    pub stream_type: u32,
    pub frame_words: usize,
    pub lfe: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameSyntaxState {
    pub explicit_exponents: bool,
    pub aht_syntax: bool,
    pub transient_syntax: bool,
    pub block_switch_syntax: bool,
    pub dither_syntax: bool,
    pub snr_strategy: u32,
    pub allocation_syntax: bool,
    pub fast_gain_syntax: bool,
    pub delta_syntax: bool,
    pub skip_syntax: bool,
    pub spx_attenuation_syntax: bool,
    pub skip_flag_position: usize,
    pub new_coupling: [bool; 6],
    pub coupling_in_use: [bool; 6],
    pub coupling_exponents: [u32; 6],
    pub lfe_exponents: [u32; 6],
    pub channel_exponents: [[u32; 5]; 6],
    pub coupling_frame_exponent: u32,
    pub channel_frame_exponents: [u32; 5],
    pub converter_exponents: [u32; 5],
    pub converter_exponents_present: bool,
    pub coupling_aht: bool,
    pub channel_aht: [bool; 6],
    pub coarse_snr: u32,
    pub fine_snr: u32,
    pub transient: [bool; 5],
    pub notch: [bool; 5],
    pub transient_location: [u32; 5],
    pub transient_length: [u32; 5],
    pub notch_code: [usize; 5],
    pub block_starts_present: bool,
}

pub fn make_frame_syntax_config(h: &BitstreamHeader) -> FrameSyntaxConfig {
    FrameSyntaxConfig {
        blocks: h.blocks,
        channels: h.channels,
        audio_coding_mode: h.audio_coding_mode,
        stream_type: h.stream_type,
        frame_words: h.frame_words,
        lfe: h.lfe,
    }
}

pub fn unpack_frame_syntax(
    bits: &mut BitReader<'_>,
    c: &FrameSyntaxConfig,
    s: &mut FrameSyntaxState,
) -> Result<()> {
    if !matches!(c.blocks, 1 | 2 | 3 | 6)
        || c.channels == 0
        || c.channels > 5
        || c.audio_coding_mode > 7
        || c.stream_type > 2
        || c.frame_words == 0
        || c.frame_words > 2048
    {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid audio-frame syntax configuration");
    }
    *s = FrameSyntaxState::default();
    s.explicit_exponents = if c.blocks == 6 { bits.read(1)? != 0 } else { true };
    s.aht_syntax = c.blocks == 6 && bits.read(1)? != 0;
    s.snr_strategy = bits.read(2)?;
    s.transient_syntax = bits.read(1)? != 0;
    s.block_switch_syntax = bits.read(1)? != 0;
    s.dither_syntax = bits.read(1)? != 0;
    s.allocation_syntax = bits.read(1)? != 0;
    s.fast_gain_syntax = bits.read(1)? != 0;
    s.delta_syntax = bits.read(1)? != 0;
    s.skip_flag_position = bits.position();
    s.skip_syntax = bits.read(1)? != 0;
    s.spx_attenuation_syntax = bits.read(1)? != 0;
    if c.audio_coding_mode > 1 {
        for b in 0..c.blocks {
            s.new_coupling[b] = b == 0 || bits.read(1)? != 0;
            s.coupling_in_use[b] = if s.new_coupling[b] {
                bits.read(1)? != 0
            } else {
                s.coupling_in_use[b - 1]
            };
        }
    }
    if s.explicit_exponents {
        for b in 0..c.blocks {
            if s.coupling_in_use[b] {
                s.coupling_exponents[b] = bits.read(2)?;
            }
            for ch in 0..c.channels {
                s.channel_exponents[b][ch] = bits.read(2)?;
            }
        }
    } else {
        if s.coupling_in_use.iter().any(|&v| v) {
            s.coupling_frame_exponent = bits.read(5)?;
        }
        for ch in 0..c.channels {
            s.channel_frame_exponents[ch] = bits.read(5)?;
        }
        for b in 0..c.blocks {
            if s.coupling_in_use[b] {
                s.coupling_exponents[b] = FRAME_EXPONENT_STRATEGIES[s.coupling_frame_exponent as usize][b];
            }
            for ch in 0..c.channels {
                s.channel_exponents[b][ch] =
                    FRAME_EXPONENT_STRATEGIES[s.channel_frame_exponents[ch] as usize][b];
            }
        }
    }
    if c.lfe {
        for b in 0..c.blocks {
            s.lfe_exponents[b] = bits.read(1)?;
        }
    }
    if c.stream_type == 0 {
        s.converter_exponents_present = c.blocks == 6 || bits.read(1)? != 0;
        if s.converter_exponents_present {
            for ch in 0..c.channels {
                s.converter_exponents[ch] = bits.read(5)?;
            }
        }
    }
    if s.aht_syntax {
        let mut coupling_changes = 0u32;
        let mut lfe_changes = 0u32;
        let mut changes = [0u32; 5];
        for b in 0..c.blocks {
            if s.new_coupling[b] || s.coupling_exponents[b] != 0 || !s.coupling_in_use[b] {
                coupling_changes += 1;
            }
            for ch in 0..c.channels {
                if s.channel_exponents[b][ch] != 0 {
                    changes[ch] += 1;
                }
            }
            if !c.lfe || s.lfe_exponents[b] != 0 {
                lfe_changes += 1;
            }
        }
        s.coupling_aht = coupling_changes == 1 && bits.read(1)? != 0;
        for ch in 0..c.channels {
            s.channel_aht[ch] = changes[ch] == 1 && bits.read(1)? != 0;
        }
        if lfe_changes == 1 {
            s.channel_aht[c.channels] = bits.read(1)? != 0;
        }
    }
    if s.snr_strategy == 0 {
        s.coarse_snr = bits.read(6)?;
        s.fine_snr = bits.read(4)?;
    }
    if s.transient_syntax {
        for ch in 0..c.channels {
            s.transient[ch] = bits.read(1)? != 0;
            if s.transient[ch] {
                s.transient_location[ch] = bits.read(10)?;
                s.transient_length[ch] = bits.read(8)?;
            }
        }
    }
    if s.spx_attenuation_syntax {
        for ch in 0..c.channels {
            s.notch[ch] = bits.read(1)? != 0;
            if s.notch[ch] {
                s.notch_code[ch] = bits.read(5)? as usize;
            }
        }
    }
    if c.blocks != 1 {
        s.block_starts_present = bits.read(1)? != 0;
        if s.block_starts_present {
            let bit_width = (usize::BITS - (c.frame_words - 1).leading_zeros()) as usize;
            bits.skip((c.blocks - 1) * (4 + bit_width))?;
        }
    }
    Ok(())
}

pub fn make_block_syntax_config(
    c: &FrameSyntaxConfig,
    s: &FrameSyntaxState,
    block: usize,
) -> Result<BlockSyntaxConfig> {
    if block >= c.blocks {
        return fail(ErrorKind::InvalidArgument, "eac3", "Invalid block index");
    }
    Ok(BlockSyntaxConfig {
        block,
        audio_coding_mode: c.audio_coding_mode,
        channels: c.channels,
        programs: if c.audio_coding_mode != 0 { 1 } else { 2 },
        bitstream_id: 16,
        lfe: c.lfe,
        block_switch_syntax: s.block_switch_syntax,
        dither_syntax: s.dither_syntax,
        new_coupling_strategy: s.new_coupling[block],
        coupling_in_use: s.coupling_in_use[block],
        explicit_exponent_strategies: s.explicit_exponents,
        coupling_exponent_strategy: s.coupling_exponents[block],
        coupling_frame_exponent_strategy: s.coupling_frame_exponent,
        lfe_exponent_strategy: s.lfe_exponents[block],
        channel_exponent_strategies: s.channel_exponents[block],
        channel_frame_exponent_strategies: s.channel_frame_exponents,
        snr_strategy: s.snr_strategy,
        frame_coarse_snr: s.coarse_snr,
        frame_fine_snr: s.fine_snr,
        allocation_parameter_syntax: s.allocation_syntax,
        fast_gain_syntax: s.fast_gain_syntax,
        conversion_snr_syntax: c.stream_type == 0,
        delta_syntax: s.delta_syntax,
        skip_syntax: s.skip_syntax,
    })
}

/// 时间片内子流身份历史（对齐 `tsh_recordframe` / `tsh_estimatestreamtypeid`）。
pub const PROGRAM_COUNT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeSliceStatus {
    Ok = 0,
    Duplicate = 8961,
    OutOfOrder = 8962,
    MissingIndependent = 8963,
    UnknownIdentity = 8964,
    InvalidId = 8965,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TimeSliceHistory {
    pub previous: [u8; PROGRAM_COUNT + 1],
    pub current: [u8; PROGRAM_COUNT + 1],
}

impl TimeSliceHistory {
    pub fn record(&mut self, stype: u32, id: u32) -> TimeSliceStatus {
        let id = id as usize;
        if id >= PROGRAM_COUNT {
            return TimeSliceStatus::InvalidId;
        }
        let bit = 1u8 << id;
        if stype == 0 {
            if (self.current[0] & bit) != 0 {
                return TimeSliceStatus::Duplicate;
            }
            if ((self.current[0] as u32) >> (id + 1)) != 0 || (id != 0 && (self.current[0] & 1) == 0) {
                return TimeSliceStatus::OutOfOrder;
            }
            self.current[0] |= bit;
            if (self.previous[0] & bit) == 0 {
                self.previous = [0; PROGRAM_COUNT + 1];
            }
            return TimeSliceStatus::Ok;
        }
        if stype != 1 {
            return TimeSliceStatus::UnknownIdentity;
        }
        if self.current[0] == 0 {
            return TimeSliceStatus::MissingIndependent;
        }
        let program = (u8::BITS - self.current[0].leading_zeros() - 1) as usize;
        let mask = &mut self.current[program + 1];
        if (*mask & bit) != 0 {
            return TimeSliceStatus::Duplicate;
        }
        if ((*mask as u32) >> (id + 1)) != 0 {
            return TimeSliceStatus::OutOfOrder;
        }
        *mask |= bit;
        TimeSliceStatus::Ok
    }

    pub fn estimate(&self) -> Option<(u16, u16)> {
        if self.previous[0] == 0 {
            return None;
        }
        if self.previous == self.current {
            return Some((0, 0));
        }
        let mut program = if self.current[0] != 0 {
            (u8::BITS - self.current[0].leading_zeros() - 1) as usize
        } else {
            0
        };
        while program < PROGRAM_COUNT {
            let bit = 1u8 << program;
            if (self.previous[0] & bit) == 0 {
                program += 1;
                continue;
            }
            if (self.current[0] & bit) == 0 {
                return Some((0, program as u16));
            }
            let missing = self.previous[program + 1] & !self.current[program + 1];
            if missing != 0 {
                return Some((1, missing.trailing_zeros() as u16));
            }
            program += 1;
        }
        None
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SubstreamIdentity {
    pub stype: u16,
    pub id: u16,
}

#[derive(Clone, Debug, Default)]
pub struct EncodedSubstreamFrame {
    pub bytes: Vec<u8>,
    pub identity: Option<SubstreamIdentity>,
    pub sample_rate: u32,
    pub blocks: u32,
    pub header_valid: bool,
    pub coherent: bool,
}

#[derive(Clone, Debug, Default)]
pub struct EncodedProgramSlice {
    pub independent: Option<EncodedSubstreamFrame>,
    pub dependent: [Option<EncodedSubstreamFrame>; PROGRAM_COUNT],
}

#[derive(Clone, Debug)]
pub struct EncodedTimeSlice {
    pub programs: [EncodedProgramSlice; PROGRAM_COUNT],
    pub valid: bool,
}

impl Default for EncodedTimeSlice {
    fn default() -> Self {
        Self {
            programs: core::array::from_fn(|_| EncodedProgramSlice::default()),
            valid: true,
        }
    }
}

/// 跨帧收集单个时间片的独立流与可选依赖流（带 lookahead）。
#[derive(Clone, Debug, Default)]
pub struct TimeSliceCollector {
    history: TimeSliceHistory,
    current: EncodedTimeSlice,
    lookahead: Option<EncodedSubstreamFrame>,
    program: usize,
    ready: bool,
    has_frames: bool,
}

impl TimeSliceCollector {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn invalidate(&mut self) {
        self.history = TimeSliceHistory::default();
        self.current = EncodedTimeSlice::default();
        self.current.valid = false;
        self.ready = true;
        self.has_frames = true;
    }

    fn check_coherence(&mut self) {
        let Some(primary) = self.current.programs[0].independent.as_ref() else {
            return;
        };
        let p_valid = primary.header_valid;
        let p_rate = primary.sample_rate;
        let p_blocks = primary.blocks;
        let check = |frame: &mut Option<EncodedSubstreamFrame>| {
            if let Some(f) = frame.as_mut() {
                f.coherent = !p_valid || !f.header_valid || (p_rate == f.sample_rate && p_blocks == f.blocks);
            }
        };
        for p in &mut self.current.programs {
            check(&mut p.independent);
            for d in &mut p.dependent {
                check(d);
            }
        }
    }

    pub fn push(&mut self, mut frame: EncodedSubstreamFrame) -> Result<TimeSliceStatus> {
        if self.ready {
            return fail(ErrorKind::State, "eac3", "Take the completed E-AC-3 time slice before adding input");
        }
        if frame.identity.is_none() {
            if let Some((stype, id)) = self.history.estimate() {
                frame.identity = Some(SubstreamIdentity { stype, id });
                frame.header_valid = false;
            } else {
                self.invalidate();
                return Ok(TimeSliceStatus::UnknownIdentity);
            }
        }
        let ident = frame.identity.unwrap();
        if ident.stype == 0 && ident.id == 0 && self.current.programs[0].independent.is_some() {
            self.lookahead = Some(frame);
            self.ready = true;
            self.check_coherence();
            return Ok(TimeSliceStatus::Ok);
        }
        let status = self.history.record(u32::from(ident.stype), u32::from(ident.id));
        if status != TimeSliceStatus::Ok {
            self.invalidate();
            return Ok(status);
        }
        if ident.stype == 0 {
            self.program = ident.id as usize;
            self.current.programs[self.program].independent = Some(frame);
        } else {
            self.current.programs[self.program].dependent[ident.id as usize] = Some(frame);
        }
        self.has_frames = true;
        Ok(TimeSliceStatus::Ok)
    }

    #[inline]
    pub fn ready(&self) -> bool {
        self.ready
    }

    pub fn finish(&mut self) -> bool {
        if !self.has_frames {
            return false;
        }
        self.ready = true;
        self.check_coherence();
        true
    }

    pub fn take(&mut self) -> Result<EncodedTimeSlice> {
        if !self.ready {
            return fail(ErrorKind::State, "eac3", "E-AC-3 time slice is incomplete");
        }
        let result = core::mem::take(&mut self.current);
        self.ready = false;
        self.has_frames = false;
        self.program = 0;
        self.history.previous = self.history.current;
        self.history.current = [0; PROGRAM_COUNT + 1];
        if let Some(frame) = self.lookahead.take() {
            let status = self.push(frame)?;
            if status != TimeSliceStatus::Ok {
                return fail(ErrorKind::State, "eac3", "E-AC-3 lookahead identity is inconsistent");
            }
        }
        Ok(result)
    }
}
