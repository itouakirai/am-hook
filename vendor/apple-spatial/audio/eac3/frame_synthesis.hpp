#pragma once
#include "frame_reconstruction.hpp"
#include "coefficient_denormalization.hpp"
#include "decoder_gain.hpp"
#include "synthesis_filterbank.hpp"
#include "transient_processing.hpp"
#include "lfe_transform.hpp"
#include "pcm_recovery.hpp"
#include "decorrelation_frame_analysis.hpp"
#include "decorrelation_processor.hpp"
#include "output_mixer.hpp"
#include <memory>

namespace MagicAapSpatial::Eac3 {
struct BedDecorrelationControl {bool enabled=false;unsigned outputMode=7;bool varianceContextFlag=false;};
struct BedDecorrelationState {
    DecorrelationFrameAnalysis analysis{0};
    DecorrelationProcessor processor;
    DecorrelationInterval retainedBands{};
    std::array<DecorrelationAnalysisBlock,6> input{};
};
struct FrameSynthesisState {
    SynthesisFilterbank filterbank;
    std::array<std::array<float,128>,6> overlap{};
    std::array<TransientState,5> transient;
    PcmConcealmentState concealment;
    std::unique_ptr<BedDecorrelationState> decorrelation;
    bool decorrelationNeedsInit=true;
    // BED_flush 0x393c08 clears these two histories only. In particular,
    // transient history/cursors and the concealment repeat count survive.
    // This is distinct from constructing a new decoder for a new stream.
    void Flush() noexcept {
        overlap={};
        concealment.transformed={};
    }
};
struct SynthesizedFrame {
    // Bitstream channel order. Output speaker mapping/mixing is downstream.
    std::array<std::array<float,SpectralBins*BlocksPerAhtFrame>,6> pcm{};
    std::array<DecoderGain,BlocksPerAhtFrame> primaryGains{};
};
// Optional caller-owned overlap views in bitstream channel order. A null
// view disables that channel, matching bed_decfrm's unbound PCM/history
// branch. mapdecbufs can transfer these views between independent/dependent
// decoders while each decoder retains its own transform/transient state.
using SynthesisOverlapViews=std::span<std::array<float,128>* const>;
// dmxd_process's direct, non-downmix output branch restores the factor of
// two after overlap-add, then clips. Keep this after transient processing.
inline void WriteDirectPcm(std::span<const float> input,std::span<float> output) {
    if(input.size()!=output.size())throw std::invalid_argument("PCM output size mismatch");
    for(std::size_t i=0;i<input.size();++i) {
        const float value=input[i]+input[i];
        output[i]=std::fmin(value < -1.0f ? -1.0f : value,1.0f);
    }
}
// BED's spectral-to-PCM path. Gain policy is explicit: callers
// must supply the verified BED controls rather than guessing a player policy.
inline void SynthesizeFrame(const UnpackedFrame& frame,const ReconstructedSpectrum& spectrum,
    const DecoderGainControl& controls,bool gainAdjustment,FrameSynthesisState& state,SynthesizedFrame& output,
    bool deferOutputGain=false,BedDecorrelationControl decorrelation={},SynthesisOverlapViews overlapViews={}) {
    const auto& h=frame.header;
    if(!overlapViews.empty() && overlapViews.size()!=h.channels+unsigned(h.lfe))
        throw std::invalid_argument("Synthesis overlap view count");
    output={};
    if(decorrelation.enabled) {
        if(!((h.audioCodingMode==7 && h.channels==5) ||
             (h.streamType==1 && h.audioCodingMode==6 && h.channels==4)) || h.blocks!=6 || h.sampleRateCode!=0)
            throw std::invalid_argument("Unverified BED decorrelation layout");
        if(!state.decorrelation)state.decorrelation=std::make_unique<BedDecorrelationState>();
        // Disabled BED frames mark initialization pending (0x37794C).
        // Re-enable runs decorr_init before analysis (0x376700..0x376710).
        // Keep the allocation and the histories that native init preserves.
        if(state.decorrelationNeedsInit) {
            state.decorrelation->analysis.Reinitialize();
            state.decorrelation->processor.Reinitialize();
            decorrelation.varianceContextFlag=false;
            state.decorrelationNeedsInit=false;
        }
        auto& analysisBlocks=state.decorrelation->input;
        state.decorrelation->processor.Configure(h.audioCodingMode,decorrelation.outputMode,h.streamType);
        for(unsigned b=0;b<h.blocks;++b) {
            const auto& syntax=frame.blocks[b];auto& input=analysisBlocks[b];
            const auto& coupling=syntax.coupling.strategy;
            input.newStrategy=coupling.newStrategy;
            if(coupling.ordinary.coupling)state.decorrelation->retainedBands=coupling.enhanced?
                DecorrelationInterval{coupling.enhancedStartBand,coupling.enhancedEndBand}:
                DecorrelationInterval{coupling.ordinary.startBand+4,coupling.ordinary.endBand+4};
            input.bands=state.decorrelation->retainedBands;
            const auto gain=SetupDecoderGain(gainAdjustment,controls,
                {std::int16_t(h.dialogue[0]),std::int16_t(h.compressionPresent[0]),std::int16_t(h.compression[0])},
                syntax.prefix.dynamicRange[0]);
            for(unsigned ch=0;ch<h.channels;++ch) {
                input.participating[ch]=coupling.ordinary.channels[ch].participating;
                auto scale=std::int16_t(syntax.exponents.channels[ch].effectiveGainRange);
                DenormalizeCoefficients(0,int(syntax.exponents.channels[ch].outputEnd),
                    std::span(spectrum.exponents[ch]).subspan(b*SpectralBins,SpectralBins),
                    std::span(spectrum.mantissas[ch]).subspan(b*SpectralBins,SpectralBins),
                    gain.mantissa,gain.exponent,scale,input.spectrum[ch]);
            }
        }
        std::array<unsigned,5> ids{};
        for(unsigned ch=0;ch<h.channels;++ch)ids[ch]=unsigned(OutputChannelMap[h.audioCodingMode][ch]);
        state.decorrelation->analysis.Process(analysisBlocks,h.channels,h.audioCodingMode,
            std::span(ids).first(h.channels),decorrelation.varianceContextFlag);
    } else state.decorrelationNeedsInit=true;
    for(unsigned b=0;b<h.blocks;++b) {
        const auto& s=frame.blocks[b];
        std::array<DecoderGain,2> gains;
        for(unsigned p=0;p<h.programs;++p)
            gains[p]=SetupDecoderGain(gainAdjustment,controls,
                {std::int16_t(h.dialogue[p]),std::int16_t(h.compressionPresent[p]),std::int16_t(h.compression[p])},
                s.prefix.dynamicRange[p]);
        output.primaryGains[b]=gains[0];
        if(decorrelation.enabled)state.decorrelation->processor.BeginBlock();
        for(unsigned ch=0;ch<h.channels+unsigned(h.lfe);++ch) {
            if(!overlapViews.empty() && !overlapViews[ch])continue;
            const auto gain=gains[h.programs==2 && ch==1?1:0];
            auto scale=std::int16_t(s.exponents.channels[ch].effectiveGainRange);
            std::array<float,SpectralBins> coefficients;
            if(deferOutputGain) {
                // BED+88 / bed_decfrm state+56: JOC keeps DRC out of the
                // coefficient path and exports gain descriptors separately.
                coefficients.fill(0);
                const auto end=s.exponents.channels[ch].outputEnd;
                if(end>SpectralBins)throw std::invalid_argument("JOC coefficient extent");
                for(unsigned i=0;i<end;++i) {
                    const auto at=b*SpectralBins+i;
                    const int exponent=std::min(int(spectrum.exponents[ch][at]),31);
                    const float value=spectrum.mantissas[ch][at]*
                        std::bit_cast<float>(0x3f800000u-(std::uint32_t(exponent)<<23));
                    coefficients[i]=std::fmin(value < -1.f ? -1.f : value,1.f);
                }
            } else DenormalizeCoefficients(0,int(s.exponents.channels[ch].outputEnd),
                std::span(spectrum.exponents[ch]).subspan(b*SpectralBins,SpectralBins),
                std::span(spectrum.mantissas[ch]).subspan(b*SpectralBins,SpectralBins),
                gain.mantissa,gain.exponent,scale,coefficients);
            if(decorrelation.enabled && ch<h.channels) {
                const auto& coupling=s.coupling.strategy;
                state.decorrelation->processor.Process(ch,unsigned(OutputChannelMap[h.audioCodingMode][ch]),h.audioCodingMode,coefficients,state.decorrelation->input[b].bands,
                    coupling.startBin,coupling.ordinary.coupling,coupling.ordinary.channels[ch].participating,
                    s.prefix.shortBlocks[ch],state.decorrelation->analysis.Targets()[b][ch]);
            }
            auto pcm=std::span(output.pcm[ch]).subspan(b*SpectralBins).first<SpectralBins>();
            auto& transformed=state.concealment.transformed[ch];
            if(ch==h.channels)TransformLfe(coefficients,transformed);
            else state.filterbank.Transform(coefficients,s.prefix.shortBlocks[ch],scale<2,transformed);
            WindowOverlap(transformed,overlapViews.empty()?state.overlap[ch]:*overlapViews[ch],pcm);
            if(ch<h.channels)ProcessTransient(b,frame.syntax.transientSyntax,frame.syntax.transient[ch],
                frame.syntax.transientLocation[ch],frame.syntax.transientLength[ch],state.transient[ch],pcm);
        }
    }
}
// The direct-output concealment DSP. Error classification and whether to
// conceal are caller policy. Output, like SynthesizeFrame, is before the
// direct mixer's factor-of-two restoration. No transient insertion runs.
inline void ConcealFrame(unsigned blocks,unsigned channels,int repeatLimit,
    FrameSynthesisState& state,SynthesizedFrame& output,SynthesisOverlapViews overlapViews={}) {
    if(blocks>BlocksPerAhtFrame || channels>6)throw std::invalid_argument("Concealment frame shape");
    if(!overlapViews.empty() && overlapViews.size()!=channels)throw std::invalid_argument("Concealment overlap view count");
    output={};
    std::array<std::array<float,SpectralBins>,6> pcm;
    for(unsigned b=0;b<blocks;++b) {
        for(auto& transient:state.transient){transient.active=0;transient.pending=0;}
        if(overlapViews.empty())state.concealment.ConcealBlock(repeatLimit,channels,state.overlap,pcm);
        else state.concealment.ConcealBlock(repeatLimit,channels,overlapViews,pcm);
        for(unsigned ch=0;ch<channels;++ch)
            std::copy(pcm[ch].begin(),pcm[ch].end(),output.pcm[ch].begin()+b*SpectralBins);
    }
}
}
