#pragma once
#include "frame_synthesis.hpp"
#include "substream_routing.hpp"
#include "substream_gain.hpp"
#include <vector>

namespace MagicAapSpatial::Eac3 {
enum class BedFrameStatus {Decoded,TransportLoss,SyntaxLoss};
// FED's AHT contour state is shared with BED through decorr+13744. BED
// initialization clears the second word, so this is an in/out control.
struct PairedDecorrelationControl {
    bool enabled=false;
    std::array<std::int32_t,2> varianceState{};
};
// JOC's direct/deferred BED path. FED reconstruction stays per substream;
// mapdecbufs supplies shared overlap storage in output-plane order.
class PairedBedSynthesis {
    FrameSynthesisState independent_,dependent_;
    std::array<std::array<float,128>,8> overlap_{};
    SynthesizedFrame scratch_;
    static SubstreamGainInput GainInput(const UnpackedFrame& frame) {
        const auto& h=frame.header;
        SubstreamGainInput result{{std::int16_t(h.dialogue[0]),std::int16_t(h.compressionPresent[0]),
            std::int16_t(h.compression[0])},{}};
        for(unsigned b=0;b<6;++b) {
            const auto& p=frame.blocks[b].prefix;
            result.controls[b]=std::uint32_t(p.dynamicRangePresent[0])|
                (std::uint32_t(std::uint16_t(p.dynamicRange[0]))<<16);
        }
        return result;
    }
    void Render(const UnpackedFrame& frame,const ReconstructedSpectrum& spectrum,
        const std::array<int,6>& route,FrameSynthesisState& state,const DecoderGainControl& controls,
        bool adjustment,std::span<float> output,BedFrameStatus status,bool decorrelation,std::int32_t& varianceState) {
        const auto& h=frame.header;
        const unsigned channels=h.channels+unsigned(h.lfe);
        std::array<std::array<float,128>*,6> views{};
        for(unsigned ch=0;ch<channels;++ch) {
            const int plane=route[OutputChannelMap[h.audioCodingMode][ch]];
            if(plane>=0)views[ch]=&overlap_[unsigned(plane)];
        }
        if(status!=BedFrameStatus::TransportLoss)state.concealment.ResetRepeatCount();
        if(status==BedFrameStatus::Decoded) {
            if(decorrelation && state.decorrelationNeedsInit)varianceState=0;
            SynthesizeFrame(frame,spectrum,controls,adjustment,state,scratch_,true,
                {decorrelation,h.audioCodingMode,varianceState!=0},std::span(views).first(channels));
        }
        else ConcealFrame(6,channels,-1,state,scratch_,std::span(views).first(channels));
        for(unsigned ch=0;ch<channels;++ch) {
            const int plane=route[OutputChannelMap[h.audioCodingMode][ch]];
            if(plane>=0)WriteDirectPcm(scratch_.pcm[ch],output.subspan(unsigned(plane)*1536,1536));
        }
    }
public:
    struct Result {
        unsigned channels{};
        std::vector<float> planar;
        // Gain descriptors use the metadata-bearing BED's own control words.
        std::array<std::uint32_t,6> descriptorControls{};
        std::array<DecoderGain,6> gains{};
    };
    Result Process(const UnpackedFrame& independent,const ReconstructedSpectrum& independentSpectrum,
        const UnpackedFrame* dependent,const ReconstructedSpectrum* dependentSpectrum,
        const DecoderGainControl& controls,bool adjustment=false,bool disableDependentCompression=false,
        BedFrameStatus independentStatus=BedFrameStatus::Decoded,BedFrameStatus dependentStatus=BedFrameStatus::Decoded,
        PairedDecorrelationControl* decorrelationControl=nullptr) {
        PairedDecorrelationControl disabled;
        auto& decorrelation=decorrelationControl?*decorrelationControl:disabled;
        const auto& h=independent.header;
        if(h.streamType || h.substream || h.audioCodingMode!=7 || h.sampleRateCode || h.blocks!=6)
            throw std::invalid_argument("Paired JOC independent layout");
        if(bool(dependent)!=bool(dependentSpectrum))throw std::invalid_argument("Paired JOC spectrum missing");
        SubstreamRouting route;
        auto selected=GainInput(independent);
        auto shared=SharedSubstreamGain{false,selected.metadata,selected.controls};
        if(dependent) {
            const auto& d=dependent->header;
            const auto map=d.channelMap;
            if(d.streamType!=1 || d.substream || d.audioCodingMode!=6 || d.lfe || d.sampleRateCode || d.blocks!=6 ||
               (map!=0x1804 && map!=0x1a00 && map!=0xa010))
                throw std::invalid_argument("Paired JOC dependent layout");
            route=MapSubstreamChannels(false,-1,true,true,h.audioCodingMode,h.lfe,d.audioCodingMode,d.lfe,map);
            if(route.dependentDisposition!=2 || route.extendedChannels!=2)
                throw std::invalid_argument("Paired JOC channel routing");
            selected=GainInput(*dependent);
            shared=SelectSubstreamGain(GainInput(independent),selected,disableDependentCompression);
        }
        // JOC's downmix contract always reserves the LFE plane. If the base
        // stream omits LFE, its zero-initialized output plane stays silent.
        Result result;result.channels=dependent?8:6;result.planar.resize(result.channels*1536);
        result.descriptorControls=selected.controls;
        // BED's concealed blocks export zero mantissa. GainHistory later
        // substitutes its last nonzero descriptor, independently of PCM loss.
        if((dependent?dependentStatus:independentStatus)==BedFrameStatus::Decoded)
            for(unsigned b=0;b<6;++b)result.gains[b]=SetupDecoderGain(adjustment,controls,shared.metadata,
                std::int16_t(shared.controls[b]>>16));
        Render(independent,independentSpectrum,route.independent,independent_,controls,adjustment,result.planar,independentStatus,
            decorrelation.enabled,decorrelation.varianceState[0]);
        if(dependent)Render(*dependent,*dependentSpectrum,route.dependent,dependent_,controls,adjustment,result.planar,dependentStatus,
            decorrelation.enabled,decorrelation.varianceState[1]);
        return result;
    }
};
}
