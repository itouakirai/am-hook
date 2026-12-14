//! E-AC-3 帧合成、配对 5.1/7.1 床声道合成、受保护元数据提取与独立解码器（移植自 PR #18）。

use crate::apple::oam::inspect_object_payload;
use crate::emdf_v2::{
    decode_verified_frame, inspect_protected_metadata, Container, ExcludedBits, ProtectedMetadata,
    ProtectionKey, Segment, VerifiedFrame, COMPANION_PAYLOAD_ID, JOC_PARAMETER_PAYLOAD_ID,
};
use crate::joc_dec::{
    classify_packet, decode_parameter_frame, EvolutionStatus, GainDescriptor, JocParseError,
    PacketClassification, ParameterFrame,
};
use crate::{fail, ErrorKind, Result};

use super::bitstream::{
    parse_frame_header, verify_frame_crc, BLOCKS_PER_AHT_FRAME, SAMPLES_PER_BLOCK, SPECTRAL_BINS,
};
use super::decorrelation::{
    decorrelation_eligible, DecorrelationAnalysisBlock, DecorrelationFrameAnalysis,
    DecorrelationHeaderInfo, DecorrelationInterval, DecorrelationProcessor,
};
use super::reconstruct::{
    reconstruct_frame_spectrum, FrameReconstructionState, ReconstructedSpectrum,
};
use super::transform::{
    clip_output_sample, denormalize_coefficients, map_substream_channels, process_transient,
    select_substream_gain, setup_decoder_gain, transform_lfe, window_overlap, write_direct_pcm,
    DecoderGain, DecoderGainControl, DecoderGainMetadata, DecoderGainPolicy, PcmConcealmentState,
    SharedSubstreamGain, SubstreamGainInput, SubstreamRouting, SynthesisFilterbank,
    TransientState, OUTPUT_CHANNEL_MAP,
};
use super::unpack::{unpack_frame_channels, FrameDitherState, UnpackedFrame};

// ---------------------------------------------------------------------------
// frame_synthesis.hpp
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub struct BedDecorrelationControl {
    pub enabled: bool,
    pub output_mode: u32,
    pub variance_context_flag: bool,
}

#[derive(Clone, Debug)]
pub struct BedDecorrelationState {
    pub analysis: DecorrelationFrameAnalysis,
    pub processor: DecorrelationProcessor,
    pub retained_bands: DecorrelationInterval,
    pub input: Box<[DecorrelationAnalysisBlock; 6]>,
}

impl Default for BedDecorrelationState {
    fn default() -> Self {
        Self {
            analysis: DecorrelationFrameAnalysis::new(0),
            processor: DecorrelationProcessor::new(),
            retained_bands: DecorrelationInterval::default(),
            input: Box::new(core::array::from_fn(|_| DecorrelationAnalysisBlock::default())),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FrameSynthesisState {
    pub filterbank: SynthesisFilterbank,
    pub overlap: [[f32; 128]; 6],
    pub transient: Box<[TransientState; 5]>,
    pub concealment: PcmConcealmentState,
    pub decorrelation: Option<Box<BedDecorrelationState>>,
    pub decorrelation_needs_init: bool,
}

impl Default for FrameSynthesisState {
    fn default() -> Self {
        Self {
            filterbank: SynthesisFilterbank::new(),
            overlap: [[0.0; 128]; 6],
            transient: Box::new(core::array::from_fn(|_| TransientState::default())),
            concealment: PcmConcealmentState::new(),
            decorrelation: None,
            decorrelation_needs_init: true,
        }
    }
}

impl FrameSynthesisState {
    /// 对应 `BED_flush`（0x393c08）：仅清空重叠窗与隐藏缓存，保留瞬态历史与重复计数。
    pub fn flush(&mut self) {
        self.overlap = [[0.0; 128]; 6];
        self.concealment.transformed = [[0.0; 256]; 6];
    }
}

#[derive(Clone, Debug)]
pub struct SynthesizedFrame {
    pub pcm: Box<[[f32; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME]; 6]>,
    pub primary_gains: [DecoderGain; BLOCKS_PER_AHT_FRAME],
}

impl Default for SynthesizedFrame {
    fn default() -> Self {
        Self {
            pcm: Box::new([[0.0; SPECTRAL_BINS * BLOCKS_PER_AHT_FRAME]; 6]),
            primary_gains: [DecoderGain::default(); BLOCKS_PER_AHT_FRAME],
        }
    }
}

/// BED 频谱到时域 PCM 合成路径（对应 `frame_synthesis.hpp::SynthesizeFrame`）。
pub fn synthesize_frame(
    frame: &UnpackedFrame,
    spectrum: &ReconstructedSpectrum,
    controls: &DecoderGainControl,
    gain_adjustment: bool,
    state: &mut FrameSynthesisState,
    output: &mut SynthesizedFrame,
    defer_output_gain: bool,
    mut decorrelation: BedDecorrelationControl,
    mut shared_overlap: Option<&mut [[f32; 128]; 8]>,
    channel_planes: Option<&[i32; 6]>,
) -> Result<()> {
    let h = &frame.header;
    let total_ch = h.channels + usize::from(h.lfe);
    for ch in 0..6 {
        output.pcm[ch].fill(0.0);
    }
    output.primary_gains = [DecoderGain::default(); BLOCKS_PER_AHT_FRAME];

    if decorrelation.enabled {
        let valid_layout = ((h.audio_coding_mode == 7 && h.channels == 5)
            || (h.stream_type == 1 && h.audio_coding_mode == 6 && h.channels == 4))
            && h.blocks == 6
            && h.sample_rate_code == 0;
        if !valid_layout {
            return fail(ErrorKind::InvalidArgument, "eac3", "Unverified BED decorrelation layout");
        }
        let dec = state.decorrelation.get_or_insert_with(|| Box::new(BedDecorrelationState::default()));
        if state.decorrelation_needs_init {
            dec.analysis.reinitialize();
            dec.processor.reinitialize();
            decorrelation.variance_context_flag = false;
            state.decorrelation_needs_init = false;
        }
        dec.processor.configure(h.audio_coding_mode as u32, decorrelation.output_mode, h.stream_type);
        for b in 0..h.blocks {
            let syntax = &frame.blocks[b];
            let inp = &mut dec.input[b];
            let coupling = &syntax.coupling.strategy;
            inp.new_strategy = coupling.new_strategy;
            if coupling.ordinary.coupling {
                dec.retained_bands = if coupling.enhanced {
                    DecorrelationInterval {
                        first: coupling.enhanced_start_band,
                        end: coupling.enhanced_end_band,
                    }
                } else {
                    DecorrelationInterval {
                        first: coupling.ordinary.start_band + 4,
                        end: coupling.ordinary.end_band + 4,
                    }
                };
            }
            inp.bands = dec.retained_bands;
            let gain = setup_decoder_gain(
                gain_adjustment,
                controls,
                &DecoderGainMetadata {
                    dialogue: h.dialogue[0] as i16,
                    compression_present: i16::from(h.compression_present[0]),
                    compression: h.compression[0] as i16,
                },
                syntax.prefix.dynamic_range[0],
            )?;
            let off = b * SPECTRAL_BINS;
            for ch in 0..h.channels {
                inp.participating[ch] = coupling.ordinary.channels[ch].participating;
                let mut scale = syntax.exponents.channels[ch].effective_gain_range as i16;
                denormalize_coefficients(
                    0,
                    syntax.exponents.channels[ch].output_end,
                    &spectrum.exponents[ch][off..off + SPECTRAL_BINS],
                    &spectrum.mantissas[ch][off..off + SPECTRAL_BINS],
                    gain.mantissa,
                    gain.exponent,
                    &mut scale,
                    &mut inp.spectrum[ch],
                )?;
            }
        }
        let mut ids = [0u32; 5];
        for ch in 0..h.channels {
            ids[ch] = OUTPUT_CHANNEL_MAP[h.audio_coding_mode][ch] as u32;
        }
        dec.analysis.process(
            &dec.input[..h.blocks],
            h.channels,
            h.audio_coding_mode as u32,
            &ids[..h.channels],
            decorrelation.variance_context_flag,
        )?;
    } else {
        state.decorrelation_needs_init = true;
    }

    for b in 0..h.blocks {
        let s = &frame.blocks[b];
        let mut gains = [DecoderGain::default(); 2];
        for p in 0..h.programs {
            gains[p] = setup_decoder_gain(
                gain_adjustment,
                controls,
                &DecoderGainMetadata {
                    dialogue: h.dialogue[p] as i16,
                    compression_present: i16::from(h.compression_present[p]),
                    compression: h.compression[p] as i16,
                },
                s.prefix.dynamic_range[p],
            )?;
        }
        output.primary_gains[b] = gains[0];
        if decorrelation.enabled {
            state.decorrelation.as_mut().unwrap().processor.begin_block();
        }
        let off = b * SPECTRAL_BINS;
        for ch in 0..total_ch {
            let bound_plane = channel_planes.map(|planes| planes[ch]);
            if let Some(plane) = bound_plane {
                if plane < 0 {
                    continue;
                }
            }
            let gain = gains[usize::from(h.programs == 2 && ch == 1)];
            let mut scale = s.exponents.channels[ch].effective_gain_range as i16;
            let mut coefficients = [0.0f32; SPECTRAL_BINS];
            if defer_output_gain {
                let end = s.exponents.channels[ch].output_end;
                if end > SPECTRAL_BINS {
                    return fail(ErrorKind::InvalidArgument, "eac3", "JOC coefficient extent");
                }
                for i in 0..end {
                    let at = off + i;
                    let exponent = i32::from(spectrum.exponents[ch][at]).min(31);
                    let value = spectrum.mantissas[ch][at]
                        * f32::from_bits(0x3f80_0000u32.wrapping_sub((exponent as u32) << 23));
                    coefficients[i] = clip_output_sample(value);
                }
            } else {
                denormalize_coefficients(
                    0,
                    s.exponents.channels[ch].output_end,
                    &spectrum.exponents[ch][off..off + SPECTRAL_BINS],
                    &spectrum.mantissas[ch][off..off + SPECTRAL_BINS],
                    gain.mantissa,
                    gain.exponent,
                    &mut scale,
                    &mut coefficients,
                )?;
            }
            if decorrelation.enabled && ch < h.channels {
                let coupling = &s.coupling.strategy;
                let dec = state.decorrelation.as_mut().unwrap();
                let bands = dec.input[b].bands;
                let targets = dec.analysis.targets()[b][ch];
                dec.processor.process(
                    ch,
                    OUTPUT_CHANNEL_MAP[h.audio_coding_mode][ch] as u32,
                    h.audio_coding_mode as u32,
                    &mut coefficients,
                    bands,
                    coupling.start_bin,
                    coupling.ordinary.coupling,
                    coupling.ordinary.channels[ch].participating,
                    s.prefix.short_blocks[ch],
                    &targets,
                )?;
            }
            let transformed = &mut state.concealment.transformed[ch];
            if ch == h.channels {
                transform_lfe(&coefficients, transformed);
            } else {
                state
                    .filterbank
                    .transform(&coefficients, s.prefix.short_blocks[ch], scale < 2, transformed)?;
            }
            let pcm_slice: &mut [f32; 256] =
                (&mut output.pcm[ch][off..off + SPECTRAL_BINS]).try_into().unwrap();
            if let (Some(ref mut pool), Some(plane)) = (&mut shared_overlap, bound_plane) {
                window_overlap(transformed, &mut pool[plane as usize], pcm_slice);
            } else {
                window_overlap(transformed, &mut state.overlap[ch], pcm_slice);
            }
            if ch < h.channels {
                process_transient(
                    b,
                    frame.syntax.transient_syntax,
                    frame.syntax.transient[ch],
                    frame.syntax.transient_location[ch],
                    frame.syntax.transient_length[ch],
                    &mut state.transient[ch],
                    pcm_slice,
                )?;
            }
        }
    }
    Ok(())
}

/// 丢帧/语法错误时的 PCM 隐藏合成（对应 `frame_synthesis.hpp::ConcealFrame`）。
pub fn conceal_frame(
    blocks: usize,
    channels: usize,
    repeat_limit: i32,
    state: &mut FrameSynthesisState,
    output: &mut SynthesizedFrame,
    mut shared_overlap: Option<&mut [[f32; 128]; 8]>,
    channel_planes: Option<&[i32; 6]>,
) -> Result<()> {
    if blocks > BLOCKS_PER_AHT_FRAME || channels > 6 {
        return fail(ErrorKind::InvalidArgument, "eac3", "Concealment frame shape");
    }
    for ch in 0..6 {
        output.pcm[ch].fill(0.0);
    }
    output.primary_gains = [DecoderGain::default(); BLOCKS_PER_AHT_FRAME];
    let mut pcm = [[0.0f32; SPECTRAL_BINS]; 6];
    for b in 0..blocks {
        for tr in state.transient.iter_mut() {
            tr.active = 0;
            tr.pending = 0;
        }
        if let (Some(ref mut pool), Some(planes)) = (&mut shared_overlap, channel_planes) {
            // 按比特流声道把共享重叠池里的对应槽位临时取出进行隐藏
            let mut local_overlap = [[0.0f32; 128]; 6];
            for ch in 0..channels {
                if planes[ch] >= 0 {
                    local_overlap[ch] = pool[planes[ch] as usize];
                }
            }
            let mut views: [Option<&mut [f32; 128]>; 6] = [None, None, None, None, None, None];
            let mut rest = &mut local_overlap[..];
            for ch in 0..channels {
                let (head, tail) = rest.split_first_mut().unwrap();
                rest = tail;
                if planes[ch] >= 0 {
                    views[ch] = Some(head);
                }
            }
            state
                .concealment
                .conceal_block_views(repeat_limit, channels, &mut views[..channels], &mut pcm)?;
            for ch in 0..channels {
                if planes[ch] >= 0 {
                    pool[planes[ch] as usize] = local_overlap[ch];
                }
            }
        } else {
            state
                .concealment
                .conceal_block(repeat_limit, channels, &mut state.overlap, &mut pcm)?;
        }
        let off = b * SPECTRAL_BINS;
        for ch in 0..channels {
            output.pcm[ch][off..off + SPECTRAL_BINS].copy_from_slice(&pcm[ch]);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// paired_bed_synthesis.hpp
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BedFrameStatus {
    Decoded,
    TransportLoss,
    SyntaxLoss,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PairedDecorrelationControl {
    pub enabled: bool,
    pub variance_state: [i32; 2],
}

#[derive(Clone, Debug, Default)]
pub struct PairedBedResult {
    pub channels: usize,
    pub planar: Vec<f32>,
    pub descriptor_controls: [u32; 6],
    pub gains: [DecoderGain; 6],
}

/// 5.1 独立子流 + 可选 7.1 依赖子流的配对 BED 合成器（共享 8 声道重叠缓冲）。
#[derive(Clone, Debug)]
pub struct PairedBedSynthesis {
    independent: FrameSynthesisState,
    dependent: FrameSynthesisState,
    overlap: [[f32; 128]; 8],
    scratch: SynthesizedFrame,
}

impl Default for PairedBedSynthesis {
    fn default() -> Self {
        Self {
            independent: FrameSynthesisState::default(),
            dependent: FrameSynthesisState::default(),
            overlap: [[0.0; 128]; 8],
            scratch: SynthesizedFrame::default(),
        }
    }
}

impl PairedBedSynthesis {
    fn gain_input(frame: &UnpackedFrame) -> SubstreamGainInput {
        let h = &frame.header;
        let mut controls = [0u32; 6];
        for b in 0..6 {
            let p = &frame.blocks[b].prefix;
            controls[b] = u32::from(p.dynamic_range_present[0])
                | (u32::from(p.dynamic_range[0] as u16) << 16);
        }
        SubstreamGainInput {
            metadata: DecoderGainMetadata {
                dialogue: h.dialogue[0] as i16,
                compression_present: i16::from(h.compression_present[0]),
                compression: h.compression[0] as i16,
            },
            controls,
        }
    }

    fn render_substream(
        frame: &UnpackedFrame,
        spectrum: &ReconstructedSpectrum,
        route: &[i32; 6],
        state: &mut FrameSynthesisState,
        overlap: &mut [[f32; 128]; 8],
        scratch: &mut SynthesizedFrame,
        controls: &DecoderGainControl,
        adjustment: bool,
        defer_output_gain: bool,
        output: &mut [f32],
        status: BedFrameStatus,
        decorrelation: bool,
        variance_state: &mut i32,
    ) -> Result<()> {
        let h = &frame.header;
        let channels = h.channels + usize::from(h.lfe);
        let mut planes = [-1i32; 6];
        for ch in 0..channels {
            let slot = OUTPUT_CHANNEL_MAP[h.audio_coding_mode][ch];
            if slot >= 0 {
                planes[ch] = route[slot as usize];
            }
        }
        if status != BedFrameStatus::TransportLoss {
            state.concealment.reset_repeat_count();
        }
        if status == BedFrameStatus::Decoded {
            if decorrelation && state.decorrelation_needs_init {
                *variance_state = 0;
            }
            synthesize_frame(
                frame,
                spectrum,
                controls,
                adjustment,
                state,
                scratch,
                defer_output_gain,
                BedDecorrelationControl {
                    enabled: decorrelation,
                    output_mode: h.audio_coding_mode as u32,
                    variance_context_flag: *variance_state != 0,
                },
                Some(overlap),
                Some(&planes),
            )?;
        } else {
            conceal_frame(6, channels, -1, state, scratch, Some(overlap), Some(&planes))?;
        }
        for ch in 0..channels {
            let plane = planes[ch];
            if plane >= 0 {
                let p = plane as usize;
                write_direct_pcm(&scratch.pcm[ch][..1536], &mut output[p * 1536..(p + 1) * 1536])?;
            }
        }
        Ok(())
    }

    pub fn process(
        &mut self,
        independent: &UnpackedFrame,
        independent_spectrum: &ReconstructedSpectrum,
        dependent: Option<(&UnpackedFrame, &ReconstructedSpectrum)>,
        controls: &DecoderGainControl,
        adjustment: bool,
        disable_dependent_compression: bool,
        defer_output_gain: bool,
        independent_status: BedFrameStatus,
        dependent_status: BedFrameStatus,
        decorrelation_control: Option<&mut PairedDecorrelationControl>,
    ) -> Result<PairedBedResult> {
        let mut disabled = PairedDecorrelationControl::default();
        let decorrelation = decorrelation_control.unwrap_or(&mut disabled);
        let h = &independent.header;
        if h.stream_type != 0
            || h.substream != 0
            || h.audio_coding_mode != 7
            || h.sample_rate_code != 0
            || h.blocks != 6
        {
            return fail(ErrorKind::InvalidArgument, "eac3", "Paired JOC independent layout");
        }
        let mut route = SubstreamRouting::default();
        let mut selected = Self::gain_input(independent);
        let mut shared = SharedSubstreamGain {
            dependent_owns_gain: false,
            metadata: selected.metadata,
            controls: selected.controls,
        };
        if let Some((dep, _)) = dependent {
            let d = &dep.header;
            let map = d.channel_map;
            if d.stream_type != 1
                || d.substream != 0
                || d.audio_coding_mode != 6
                || d.lfe
                || d.sample_rate_code != 0
                || d.blocks != 6
                || !matches!(map, 0x1804 | 0x1a00 | 0xa010)
            {
                return fail(ErrorKind::InvalidArgument, "eac3", "Paired JOC dependent layout");
            }
            route = map_substream_channels(
                false,
                -1,
                true,
                true,
                h.audio_coding_mode as u32,
                h.lfe,
                d.audio_coding_mode as u32,
                d.lfe,
                map,
            )?;
            if route.dependent_disposition != 2 || route.extended_channels != 2 {
                return fail(ErrorKind::InvalidArgument, "eac3", "Paired JOC channel routing");
            }
            selected = Self::gain_input(dep);
            shared = select_substream_gain(
                &Self::gain_input(independent),
                &selected,
                disable_dependent_compression,
            );
        }
        let channels = if dependent.is_some() { 8 } else { 6 };
        let mut result = PairedBedResult {
            channels,
            planar: vec![0.0; channels * 1536],
            descriptor_controls: selected.controls,
            gains: [DecoderGain::default(); 6],
        };
        let active_status = if dependent.is_some() { dependent_status } else { independent_status };
        if active_status == BedFrameStatus::Decoded {
            for b in 0..6 {
                result.gains[b] = setup_decoder_gain(
                    adjustment,
                    controls,
                    &shared.metadata,
                    (shared.controls[b] >> 16) as i16,
                )?;
            }
        }
        Self::render_substream(
            independent,
            independent_spectrum,
            &route.independent,
            &mut self.independent,
            &mut self.overlap,
            &mut self.scratch,
            controls,
            adjustment,
            defer_output_gain,
            &mut result.planar,
            independent_status,
            decorrelation.enabled,
            &mut decorrelation.variance_state[0],
        )?;
        if let Some((dep, dep_spec)) = dependent {
            Self::render_substream(
                dep,
                dep_spec,
                &route.dependent,
                &mut self.dependent,
                &mut self.overlap,
                &mut self.scratch,
                controls,
                adjustment,
                defer_output_gain,
                &mut result.planar,
                dependent_status,
                decorrelation.enabled,
                &mut decorrelation.variance_state[1],
            )?;
        }
        Ok(result)
    }
}

// ---------------------------------------------------------------------------
// frame_metadata.hpp & decoded_frame_metadata.hpp
// ---------------------------------------------------------------------------

fn frame_metadata_boundaries(frame: &UnpackedFrame) -> Result<(Vec<Segment>, Vec<ExcludedBits>)> {
    let h = &frame.header;
    if h.stream_type > 1 || h.substream != 0 || h.blocks != 6 {
        return fail(
            ErrorKind::InvalidArgument,
            "eac3",
            "Atmos metadata requires an independent or dependent six-block substream-zero frame",
        );
    }
    let mut segments = Vec::with_capacity(6);
    let mut exclusions = Vec::with_capacity(11);
    exclusions.push(ExcludedBits { first: 0, last: 31 });
    for range in [h.information_syntax, h.additional_syntax] {
        if range.count == 0 {
            return fail(ErrorKind::InvalidArgument, "eac3", "Missing protected syntax boundary");
        }
        exclusions.push(ExcludedBits {
            first: range.start,
            last: range.start + range.count - 1,
        });
    }
    exclusions.push(ExcludedBits {
        first: frame.syntax.skip_flag_position,
        last: frame.syntax.skip_flag_position,
    });
    if frame.syntax.skip_syntax {
        for b in 0..h.blocks {
            let skip = &frame.blocks[b].skip;
            if skip.present {
                segments.push(Segment {
                    bit_offset: skip.payload_offset,
                    byte_count: skip.byte_count,
                });
            }
            exclusions.push(ExcludedBits {
                first: skip.syntax_start,
                last: skip.syntax_end,
            });
        }
    }
    let total_bits = frame.frame.len() * 8;
    if frame.final_bit < total_bits {
        exclusions.push(ExcludedBits {
            first: frame.final_bit,
            last: total_bits - 1,
        });
    }
    Ok((segments, exclusions))
}

pub fn verify_frame_metadata(frame: &UnpackedFrame, key: &ProtectionKey) -> Result<VerifiedFrame> {
    let (segments, exclusions) = frame_metadata_boundaries(frame)?;
    decode_verified_frame(&frame.frame, &segments, &exclusions, &[], key)
}

pub fn inspect_frame_metadata(frame: &UnpackedFrame, key: &ProtectionKey) -> Result<ProtectedMetadata> {
    let (segments, exclusions) = frame_metadata_boundaries(frame)?;
    inspect_protected_metadata(&frame.frame, &segments, &exclusions, &[], key)
}

/// 单个时间片解码后的基础 5.1/7.1 PCM 与验证过的 JOC/OAM 元数据。
#[derive(Clone, Debug)]
pub struct DecodedBaseFrame {
    pub sample_rate: u32,
    pub samples: usize,
    pub channels: usize,
    pub planar: Vec<f32>,
    pub metadata: Container,
    pub parameters: Option<ParameterFrame>,
    pub oam_payload: Option<Vec<u8>>,
    pub oam_sample_offset: u32,
    pub packet: PacketClassification,
    pub has_parameters: bool,
    pub has_objects: bool,
    pub concealed: bool,
    pub deferred_gains: Option<[GainDescriptor; 6]>,
    pub parser_clip_gain: Option<u32>,
}

impl Default for DecodedBaseFrame {
    fn default() -> Self {
        Self {
            sample_rate: 48000,
            samples: 1536,
            channels: 0,
            planar: Vec::new(),
            metadata: Container::default(),
            parameters: None,
            oam_payload: None,
            oam_sample_offset: 0,
            packet: PacketClassification {
                input_status: 0,
                pass_joc: true,
                pass_companion: true,
            },
            has_parameters: false,
            has_objects: false,
            concealed: false,
            deferred_gains: None,
            parser_clip_gain: None,
        }
    }
}

/// 解析受保护帧元数据（支持恢复路径与去相关抑制判定）。
pub fn decode_native_frame_metadata(
    frame: &UnpackedFrame,
    key: &ProtectionKey,
    recover: bool,
    primary_mode: u32,
    dependent_map: u16,
    suppress_base_decorrelation: &mut bool,
) -> Result<DecodedBaseFrame> {
    let mut result = DecodedBaseFrame::default();
    *suppress_base_decorrelation = false;
    if !recover {
        let verified = verify_frame_metadata(frame, key)?;
        *suppress_base_decorrelation = true;
        if let Some(oam) = verified.metadata.find(COMPANION_PAYLOAD_ID) {
            result.oam_payload = Some(oam.data.clone());
            result.oam_sample_offset = oam.sample_offset.unwrap_or(0) as u32;
        }
        result.metadata = verified.metadata;
        result.parameters = Some(verified.parameters);
        result.has_parameters = true;
        result.has_objects = true;
        return Ok(result);
    }
    let inspected = inspect_frame_metadata(frame, key)?;
    result.metadata = inspected.metadata;
    let joc_data = result.metadata.find(JOC_PARAMETER_PAYLOAD_ID).map(|p| p.data.clone());
    let oam_entry = result
        .metadata
        .find(COMPANION_PAYLOAD_ID)
        .map(|p| (p.data.clone(), p.sample_offset.unwrap_or(0) as u32));
    let has_joc_payload = joc_data.is_some();
    let has_oam_payload = oam_entry.is_some();
    *suppress_base_decorrelation = inspected.status == EvolutionStatus::Present && has_joc_payload;
    result.packet = classify_packet(
        false,
        inspected.status,
        false,
        has_joc_payload,
        has_oam_payload,
        48000,
        primary_mode,
        u32::from(dependent_map),
    );
    result.has_parameters = result.packet.pass_joc;
    result.has_objects = result.packet.pass_companion;
    if result.has_parameters {
        let data = joc_data.as_deref().unwrap();
        match decode_parameter_frame(data) {
            Ok(params) => {
                result.parameters = Some(params);
            }
            Err(JocParseError::Parameter(err)) => {
                result.packet.input_status = 6;
                result.packet.pass_joc = false;
                result.has_parameters = false;
                result.parser_clip_gain = Some(err.clip_gain);
            }
            Err(JocParseError::Fatal(err)) => return Err(err),
        }
    }
    if result.has_objects {
        let (data, offset) = oam_entry.unwrap();
        // 校验 OAM 语法合法性，同时保留原始字节供 Apple OAR 与 OAMD 两套消费方使用
        let _ = inspect_object_payload(&data, 160)?;
        result.oam_payload = Some(data);
        result.oam_sample_offset = offset;
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// native_time_slice_decoder.hpp
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct FrontEnd {
    dither: FrameDitherState,
    reconstruction: FrameReconstructionState,
    frame: UnpackedFrame,
    spectrum: ReconstructedSpectrum,
    controls: [u32; 6],
    initialized: bool,
}

#[derive(Clone, Debug, Default)]
struct TimeSliceDecoderState {
    independent: FrontEnd,
    dependent: FrontEnd,
    bed: PairedBedSynthesis,
    failed: bool,
}

/// Atmos JOC 专用纯 Rust 5.1 / 7.1 配对时间片 E-AC-3 解码器（延迟 DRC 增益供 JOC 后级应用）。
#[derive(Clone, Debug)]
pub struct NativeTimeSlicePcmDecoder {
    state: Box<TimeSliceDecoderState>,
    controls: DecoderGainControl,
    adjustment: bool,
}

impl Default for NativeTimeSlicePcmDecoder {
    fn default() -> Self {
        Self::new(DecoderGainPolicy::new().control, false)
    }
}

impl NativeTimeSlicePcmDecoder {
    pub fn new(controls: DecoderGainControl, adjustment: bool) -> Self {
        Self {
            state: Box::new(TimeSliceDecoderState::default()),
            controls,
            adjustment,
        }
    }

    pub fn reset(&mut self) {
        *self.state = TimeSliceDecoderState::default();
    }

    fn unpack_substream(
        s: &mut FrontEnd,
        bytes: &[u8],
        dependent: bool,
        recover: bool,
    ) -> Result<BedFrameStatus> {
        if !verify_frame_crc(bytes) {
            if !recover || !s.initialized {
                return fail(ErrorKind::Eac3Syncframe, "eac3", "E-AC-3 transport loss before a verified layout");
            }
            return Ok(BedFrameStatus::TransportLoss);
        }
        let error = unpack_frame_channels(bytes, &mut s.dither, &mut s.frame)?;
        let h = &s.frame.header;
        let layout = if dependent {
            h.stream_type == 1
                && h.audio_coding_mode == 6
                && !h.lfe
                && matches!(h.channel_map, 0x1804 | 0x1a00 | 0xa010)
        } else {
            h.stream_type == 0 && h.audio_coding_mode == 7
        };
        if !layout || h.substream != 0 || h.blocks != 6 || h.sample_rate_code != 0 {
            return fail(ErrorKind::LayoutUnsupported, "eac3", "Unsupported native JOC time-slice layout");
        }
        for b in 0..6 {
            let prefix = &mut s.frame.blocks[b].prefix;
            if s.frame.block_start[b] != 0 {
                s.controls[b] = u32::from(prefix.dynamic_range_present[0])
                    | (u32::from(prefix.dynamic_range[0] as u16) << 16);
            } else {
                prefix.dynamic_range_present[0] = (s.controls[b] & 0xffff) != 0;
                prefix.dynamic_range[0] = (s.controls[b] >> 16) as i16;
            }
        }
        if error > 0 {
            if !recover || !s.initialized || s.frame.block_start[0] == 0 {
                return fail(ErrorKind::Eac3Syncframe, "eac3", format!("Native E-AC-3 frame syntax error ({error})"));
            }
            return Ok(BedFrameStatus::SyntaxLoss);
        }
        reconstruct_frame_spectrum(&s.frame, &mut s.dither, &mut s.reconstruction, &mut s.spectrum)?;
        s.initialized = true;
        Ok(BedFrameStatus::Decoded)
    }

    pub fn decode_collected(
        &mut self,
        bytes: &[u8],
        frame_sizes: &[usize],
        recover: bool,
    ) -> Result<DecodedBaseFrame> {
        let key = ProtectionKey::default();
        self.run(bytes, &key, recover, frame_sizes)
    }

    pub fn decode_for_playback(&mut self, bytes: &[u8]) -> Result<DecodedBaseFrame> {
        let key = ProtectionKey::default();
        self.run(bytes, &key, true, &[])
    }

    pub fn decode_strict(&mut self, bytes: &[u8]) -> Result<DecodedBaseFrame> {
        let key = ProtectionKey::default();
        self.run(bytes, &key, false, &[])
    }

    fn run(
        &mut self,
        bytes: &[u8],
        key: &ProtectionKey,
        recover: bool,
        frame_sizes: &[usize],
    ) -> Result<DecodedBaseFrame> {
        if self.state.failed {
            return fail(ErrorKind::State, "eac3", "Reset native time-slice decoder after failure");
        }
        let outcome = self.run_inner(bytes, key, recover, frame_sizes);
        if outcome.is_err() {
            self.state.failed = true;
        }
        outcome
    }

    fn run_inner(
        &mut self,
        bytes: &[u8],
        key: &ProtectionKey,
        recover: bool,
        frame_sizes: &[usize],
    ) -> Result<DecodedBaseFrame> {
        let s = &mut *self.state;
        let (independent, dependent): (&[u8], Option<&[u8]>) = if !frame_sizes.is_empty() {
            let has_dep = frame_sizes.len() == 2;
            if frame_sizes.len() > 2
                || frame_sizes[0] > bytes.len()
                || if has_dep {
                    frame_sizes[1] != bytes.len() - frame_sizes[0]
                } else {
                    frame_sizes[0] != bytes.len()
                }
            {
                return fail(ErrorKind::Eac3Syncframe, "eac3", "Invalid collected E-AC-3 frame boundaries");
            }
            if has_dep {
                (&bytes[..frame_sizes[0]], Some(&bytes[frame_sizes[0]..]))
            } else {
                (&bytes[..frame_sizes[0]], None)
            }
        } else if bytes.len() >= 6 && bytes[0] == 0x0b && bytes[1] == 0x77 {
            let first = 2 * (1 + (((bytes[2] & 7) as usize) * 256 + bytes[3] as usize));
            if first < bytes.len() {
                if first < 6 {
                    return fail(ErrorKind::Eac3Syncframe, "eac3", "Invalid E-AC-3 group boundary");
                }
                (&bytes[..first], Some(&bytes[first..]))
            } else {
                (bytes, None)
            }
        } else {
            (bytes, None)
        };

        let paired = dependent.is_some();
        let is = Self::unpack_substream(&mut s.independent, independent, false, recover)?;
        let ds = if let Some(dep_bytes) = dependent {
            Self::unpack_substream(&mut s.dependent, dep_bytes, true, recover)?
        } else {
            BedFrameStatus::Decoded
        };

        let selected_status = if paired { ds } else { is };
        let mut result = DecodedBaseFrame::default();
        let mut suppress_base_decorrelation = false;
        if selected_status == BedFrameStatus::Decoded {
            let (selected_frame, dep_map) = if paired {
                (&s.dependent.frame, s.dependent.frame.header.channel_map)
            } else {
                (&s.independent.frame, 0u16)
            };
            result = decode_native_frame_metadata(
                selected_frame,
                key,
                recover,
                7,
                dep_map,
                &mut suppress_base_decorrelation,
            )?;
        }

        let transport_loss = is == BedFrameStatus::TransportLoss || ds == BedFrameStatus::TransportLoss;
        if transport_loss {
            result.packet = PacketClassification {
                input_status: 7,
                pass_joc: false,
                pass_companion: false,
            };
            result.has_parameters = false;
            result.has_objects = false;
        } else if selected_status != BedFrameStatus::Decoded {
            result.packet = PacketClassification {
                input_status: 5,
                pass_joc: false,
                pass_companion: false,
            };
            result.has_parameters = false;
            result.has_objects = false;
        }
        if result.has_parameters {
            let expected = if paired { 7 } else { 5 };
            if result.parameters.as_ref().is_some_and(|p| p.downmix_channels != expected) {
                return fail(ErrorKind::LayoutUnsupported, "eac3", "Native E-AC-3/JOC downmix layout mismatch");
            }
        }

        let ih = &s.independent.frame.header;
        let dep_map = if paired { s.dependent.frame.header.channel_map } else { 0 };
        let decorr_ok = decorrelation_eligible(
            DecorrelationHeaderInfo {
                blocks: ih.blocks as u32,
                sample_rate_code: ih.sample_rate_code,
                bitstream_id: ih.bitstream_id,
                audio_coding_mode: ih.audio_coding_mode as u32,
            },
            0xffff,
            dep_map,
        ) && !suppress_base_decorrelation;
        let mut decorrelation = PairedDecorrelationControl {
            enabled: decorr_ok,
            variance_state: [
                s.independent.dither.analysis.state,
                s.dependent.dither.analysis.state,
            ],
        };
        let dep_pair = if paired {
            Some((&s.dependent.frame, &s.dependent.spectrum))
        } else {
            None
        };
        let output = s.bed.process(
            &s.independent.frame,
            &s.independent.spectrum,
            dep_pair,
            &self.controls,
            self.adjustment,
            false,
            true,
            is,
            ds,
            Some(&mut decorrelation),
        )?;
        s.independent.dither.analysis.state = decorrelation.variance_state[0];
        s.dependent.dither.analysis.state = decorrelation.variance_state[1];

        result.sample_rate = 48000;
        result.samples = 1536;
        result.channels = output.channels;
        result.planar = output.planar;
        let selected_controls = if paired { &s.dependent.controls } else { &s.independent.controls };
        let mut gains = [GainDescriptor::default(); 6];
        for b in 0..6 {
            gains[b] = GainDescriptor {
                control: selected_controls[b],
                exponent: output.gains[b].exponent,
                reserved: 0,
                mantissa: output.gains[b].mantissa,
            };
        }
        result.deferred_gains = Some(gains);
        result.concealed = is != BedFrameStatus::Decoded || ds != BedFrameStatus::Decoded;
        if result.planar.iter().any(|v| !v.is_finite()) {
            return fail(ErrorKind::Render, "eac3", "Nonfinite native paired PCM");
        }
        Ok(result)
    }
}

// ---------------------------------------------------------------------------
// 通用纯 Rust E-AC-3 -> 平面浮点 PCM 解码器（替代 web/ec3/ec3.wasm）
// ---------------------------------------------------------------------------

/// 供 `web/ec3/decode-worker.js` 使用的纯 Rust E-AC-3 解码结果（Web Audio 标准声道顺序）。
#[derive(Clone, Debug, Default)]
pub struct StandaloneEc3Frame {
    pub channels: usize,
    pub sample_rate: u32,
    pub samples: usize,
    /// 平面排列 `[channels][samples]`（5.1 为 L,R,C,LFE,Ls,Rs；7.1 再加 Lb,Rb）。
    pub planar: Vec<f32>,
}

/// 通用无 FFmpeg E-AC-3 解码器：支持 5.1+7.1 配对流及任意独立 `acmod` 0..7 / 1..6 块 / 32..48 kHz 流。
#[derive(Clone, Debug)]
pub struct StandaloneEc3Decoder {
    independent: FrontEnd,
    dependent: FrontEnd,
    single_synth: FrameSynthesisState,
    single_scratch: SynthesizedFrame,
    paired_bed: PairedBedSynthesis,
    controls: DecoderGainControl,
    last: StandaloneEc3Frame,
}

impl Default for StandaloneEc3Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl StandaloneEc3Decoder {
    pub fn new() -> Self {
        Self {
            independent: FrontEnd::default(),
            dependent: FrontEnd::default(),
            single_synth: FrameSynthesisState::default(),
            single_scratch: SynthesizedFrame::default(),
            paired_bed: PairedBedSynthesis::default(),
            controls: DecoderGainPolicy::new().control,
            last: StandaloneEc3Frame::default(),
        }
    }

    pub fn flush(&mut self) {
        *self = Self::new();
    }

    pub fn last_frame(&self) -> &StandaloneEc3Frame {
        &self.last
    }

    /// 解码单个 MP4 E-AC-3 样本（可含 1 个独立帧或独立帧 + 依赖-0 帧）。
    pub fn decode_packet(&mut self, packet: &[u8]) -> Result<&StandaloneEc3Frame> {
        if packet.len() < 7 || packet[0] != 0x0b || packet[1] != 0x77 {
            return fail(ErrorKind::Eac3Syncframe, "eac3", "Invalid E-AC-3 syncframe");
        }
        let h0 = parse_frame_header(packet)?;
        if h0.bytes > packet.len() {
            return fail(ErrorKind::Eac3Syncframe, "eac3", "Truncated E-AC-3 syncframe");
        }
        let indep_bytes = &packet[..h0.bytes];
        let mut dep_bytes: Option<&[u8]> = None;
        let mut pos = h0.bytes;
        while pos < packet.len() {
            let sub_h = parse_frame_header(&packet[pos..])?;
            if pos + sub_h.bytes > packet.len() {
                return fail(ErrorKind::Eac3Syncframe, "eac3", "Truncated E-AC-3 substream");
            }
            if sub_h.stream_type == 1 && sub_h.substream == 0 && dep_bytes.is_none() {
                dep_bytes = Some(&packet[pos..pos + sub_h.bytes]);
            }
            pos += sub_h.bytes;
        }

        // 解包独立子流
        if !verify_frame_crc(indep_bytes) {
            return fail(ErrorKind::Eac3Syncframe, "eac3", "E-AC-3 frame CRC failed");
        }
        let err0 = unpack_frame_channels(indep_bytes, &mut self.independent.dither, &mut self.independent.frame)?;
        if err0 > 0 {
            return fail(ErrorKind::Eac3Syncframe, "eac3", format!("E-AC-3 syntax error ({err0})"));
        }
        reconstruct_frame_spectrum(
            &self.independent.frame,
            &mut self.independent.dither,
            &mut self.independent.reconstruction,
            &mut self.independent.spectrum,
        )?;

        // 检查是否可走 5.1 + 7.1 配对合成路径
        if let Some(db) = dep_bytes {
            let ih = &self.independent.frame.header;
            if ih.stream_type == 0 && ih.substream == 0 && ih.audio_coding_mode == 7 && ih.blocks == 6 && ih.sample_rate_code == 0 {
                if !verify_frame_crc(db) {
                    return fail(ErrorKind::Eac3Syncframe, "eac3", "Dependent E-AC-3 frame CRC failed");
                }
                let err1 = unpack_frame_channels(db, &mut self.dependent.dither, &mut self.dependent.frame)?;
                if err1 > 0 {
                    return fail(ErrorKind::Eac3Syncframe, "eac3", format!("Dependent E-AC-3 syntax error ({err1})"));
                }
                let dh = &self.dependent.frame.header;
                if dh.stream_type == 1
                    && dh.substream == 0
                    && dh.audio_coding_mode == 6
                    && !dh.lfe
                    && dh.blocks == 6
                    && dh.sample_rate_code == 0
                    && matches!(dh.channel_map, 0x1804 | 0x1a00 | 0xa010)
                {
                    reconstruct_frame_spectrum(
                        &self.dependent.frame,
                        &mut self.dependent.dither,
                        &mut self.dependent.reconstruction,
                        &mut self.dependent.spectrum,
                    )?;
                    let out = self.paired_bed.process(
                        &self.independent.frame,
                        &self.independent.spectrum,
                        Some((&self.dependent.frame, &self.dependent.spectrum)),
                        &self.controls,
                        false,
                        false,
                        false,
                        BedFrameStatus::Decoded,
                        BedFrameStatus::Decoded,
                        None,
                    )?;
                    self.last = StandaloneEc3Frame {
                        channels: out.channels,
                        sample_rate: h0.sample_rate,
                        samples: h0.samples(),
                        planar: out.planar,
                    };
                    return Ok(&self.last);
                }
            }
        }

        // 通用单子流合成路径（任意 acmod 0..7，可选 LFE，1/2/3/6 块，32/44.1/48 kHz）
        synthesize_frame(
            &self.independent.frame,
            &self.independent.spectrum,
            &self.controls,
            false,
            &mut self.single_synth,
            &mut self.single_scratch,
            false,
            BedDecorrelationControl::default(),
            None,
            None,
        )?;
        let ih = &self.independent.frame.header;
        let samples = ih.blocks * SAMPLES_PER_BLOCK;
        let out_ch = ih.channels + usize::from(ih.lfe);
        // 比特流声道序重排到标准 Web Audio / FFmpeg 平面顺序
        // acmod 7 (5.1): bitstream [L, C, R, Ls, Rs, LFE] -> output [L, R, C, LFE, Ls, Rs]
        let order: &[usize] = match (ih.audio_coding_mode, ih.lfe) {
            (7, true) => &[0, 2, 1, 5, 3, 4],
            (7, false) => &[0, 2, 1, 3, 4],
            (6, true) => &[0, 1, 4, 2, 3],
            (5, true) => &[0, 2, 1, 4, 3],
            (5, false) => &[0, 2, 1, 3],
            (3, true) => &[0, 2, 1, 3],
            (3, false) => &[0, 2, 1],
            _ => &[0, 1, 2, 3, 4, 5],
        };
        let mut planar = vec![0.0f32; out_ch * samples];
        for dst_ch in 0..out_ch {
            let src_ch = order[dst_ch];
            write_direct_pcm(
                &self.single_scratch.pcm[src_ch][..samples],
                &mut planar[dst_ch * samples..(dst_ch + 1) * samples],
            )?;
        }
        self.last = StandaloneEc3Frame {
            channels: out_ch,
            sample_rate: h0.sample_rate,
            samples,
            planar,
        };
        Ok(&self.last)
    }
}
