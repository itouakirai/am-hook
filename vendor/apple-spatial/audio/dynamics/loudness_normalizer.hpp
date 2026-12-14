#pragma once
#include "loudness_normalizer_stages.hpp"

namespace MagicAapSpatial {
// Fixed configuration recovered from the headphone preset: quality 3,
// algorithm 2, K weighting, AGC off, compressor on, automatic reset off.
// Meter collection remains disabled as in the DSP constructor (0x3ACD48).
// Native render-call boundaries affect transient and fast-envelope decisions.
class AppleLoudnessNormalizer48 {
public:
    static constexpr std::size_t maxBlock=512,latency=144;
    // AudioDSP 0x51C16C resets the two arbitration meter references to -100 dB.
    // Their runtime updates are gated by meter collection, disabled here.
    static constexpr float nativeMeterReferenceResetDb=-100.f;
    explicit AppleLoudnessNormalizer48(const std::filesystem::path& preset):gain_(preset) {
        const auto data=ReadBinaryPlist(ReadAsset(preset)).At("data").data;
        const auto be=[&](std::size_t i) {
            return std::uint32_t(data.at(i))<<24|std::uint32_t(data.at(i+1))<<16|
                   std::uint32_t(data.at(i+2))<<8|data.at(i+3);
        };
        std::array<float,45> p{};
        for(std::size_t at=12;at<data.size();at+=8)if(be(at)<p.size())p[be(at)]=std::bit_cast<float>(be(at+4));
        if(p[3]!=3||p[6]!=3||p[10]!=0||p[12]!=8||p[13]!=2||p[28]!=-15||p[30]!=0||p[31]!=1
           ||p[33]!=0||p[34]!=0||p[35]!=0||p[36]!=0||p[39]!=0||p[40]!=0||p[43]!=0||p[44]!=-3)
            throw std::invalid_argument("Unsupported normalizer detector configuration");
        Reset();
    }
    void Reset() {
        front_.Reset();history_.Reset(-15);arbitration_.Reset(-15);gain_.Reset(-15);
        powers_.fill(1.0000002248489182e-7f);historyDelay_.fill(-15);
        powerCursor_=historyPhase_=delayCursor_=slowPhase_=0;
        historyHeld_=-15;transientEnvelope_=previousPeak_=0;
    }
    void Process(std::span<float> left,std::span<float> right) {
        if(left.size()!=right.size()||left.size()>maxBlock)
            throw std::invalid_argument("Normalizer block must have equal channels and at most 512 frames");
        for(std::size_t i=0;i<left.size();++i)
            if(!std::isfinite(left[i])||!std::isfinite(right[i]))throw std::invalid_argument("Nonfinite normalizer input");
        if(left.empty())return;
        std::array<float,9> levels{},powers{},historyTicks{},expanded{},detector{};
        std::array<std::size_t,9> positions{};
        std::size_t count=0,ticks=0;
        for(std::size_t i=0;i<left.size();++i)if(const auto level=front_.Process(left[i],right[i])) {
            levels[count]=*level;powers[count]=front_.Power();positions[count++]=i;
        }
        // 0x51C64C computes the 600-value power-window mean BEFORE inserting
        // the next group. It advances the histogram once per 64 level samples.
        for(std::size_t i=0;i<count;++i) {
            if(historyPhase_==0) {
                float sum=0;
                for(std::size_t j=0;j<powers_.size();++j)sum+=powers_[(powerCursor_+j)%powers_.size()];
                const float next=history_.Process(sum/float(powers_.size()));
                historyTicks[ticks++]=historyDelay_[delayCursor_];historyDelay_[delayCursor_]=next;
                delayCursor_=(delayCursor_+1)%historyDelay_.size();
            }
            powers_[powerCursor_]=powers[i];powerCursor_=(powerCursor_+1)%powers_.size();
            historyPhase_=(historyPhase_+1)%64;
        }
        if(count) {
            const float peak=*std::max_element(levels.begin(),levels.begin()+count);
            const float probe=std::max(peak,-70.f);
            const float slope=float(750.f*(probe-previousPeak_)/double(count)/100.);
            previousPeak_=probe;
            const bool shift=probe>transientEnvelope_+4.f&&slope<1.f&&peak<history_.Level()-10.f;
            float next=transientEnvelope_+(probe-transientEnvelope_)*10.f/750.f*float(count);
            if(probe<transientEnvelope_)next=probe;
            // The native fast rise is taken before the history-level gate.
            if(probe>transientEnvelope_+4.f&&slope<1.f)next=probe;
            transientEnvelope_=next;
            if(shift) {
                history_.ShiftDown();for(auto& x:historyDelay_)x-=1.5f;
                for(std::size_t i=0;i<ticks;++i)historyTicks[i]-=1.5f;
                historyHeld_-=1.5f;arbitration_.ShiftHistoryDown();
            }
            std::size_t tick=0,slow=0;
            // Low-rate /8 expansion is a hold, preserving its cross-call phase.
            const auto startHistoryPhase=(historyPhase_+64-count%64)%64;
            for(std::size_t i=0;i<count;++i) {
                if((startHistoryPhase+i)%64==0)historyHeld_=historyTicks[tick++];
                if(slowPhase_==0)expanded[slow++]=historyHeld_;
                slowPhase_=(slowPhase_+1)%8;
            }
            arbitration_.Process(std::span(levels).first(count),std::span(expanded).first(slow),
                                 nativeMeterReferenceResetDb,nativeMeterReferenceResetDb,
                                 std::span(detector).first(count));
        }
        std::size_t used=0;
        for(std::size_t i=0;i<left.size();++i) {
            std::optional<float> value;
            if(used<count&&positions[used]==i)value=detector[used++];
            const auto y=gain_.Process(left[i],right[i],value);left[i]=y[0];right[i]=y[1];
        }
    }
private:
    AppleNormalizerFrontEnd48 front_;
    AppleNormalizerHistory48 history_;
    AppleNormalizerArbitration48 arbitration_;
    AppleNormalizerGainStage48 gain_;
    std::array<float,600> powers_{};
    std::array<float,3> historyDelay_{};
    std::size_t powerCursor_=0,historyPhase_=0,delayCursor_=0,slowPhase_=0;
    float historyHeld_=-15,transientEnvelope_=0,previousPeak_=0;
};
}
