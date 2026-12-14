#pragma once
#include "../../src/runtime_config.hpp"
#include "../assets_io/apple_asset.hpp"
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <optional>
#include <span>
#include <vector>
#include "dynamics_biquad.hpp"
#include "loudness_normalizer_curve.hpp"
namespace MagicAapSpatial {
namespace AppleDynamicsDetail {
inline constexpr unsigned DetectorDecimation=64;
inline constexpr float FrontEndEnvelopeMs=30.f, FrontEndPowerFloor=1.e-12f;
inline constexpr float FrontEndInitialPower=1.0000002248489182e-7f;
// AudioDSP 0x4F0474, including the dedicated 48000 Hz coefficient branch.
struct KWeighting {
    Biquad shelf{1.5351248979568481f,-2.6916961669921875f,1.1983928680419922f,
                 -1.6906592845916748f,.73248076f};
    Biquad highpass{1,-2,1,-1.9900474548339844f,.9900722503662109f};
    float Process(float x) {return highpass.Process(shelf.Process(x));}
    void Reset() {shelf.Reset();highpass.Reset();}
};
}

// 0x51C64C: K weighting -> sum of channel powers (NOT mean) -> floor ->
// type-27 30 ms envelope -> sample selection at 750 Hz. The selected level
// is input to the still separate adaptive detector, not directly to the curve.
class AppleNormalizerFrontEnd48 {
public:
    AppleNormalizerFrontEnd48(): pole_(std::exp(-1.f/(float(Runtime::SampleRate)*AppleDynamicsDetail::FrontEndEnvelopeMs/1000.f))) {}
    std::optional<float> Process(float left,float right) {
        const float l=left_.Process(left),r=right_.Process(right);
        const float power=std::max(l*l+r*r,AppleDynamicsDetail::FrontEndPowerFloor);
        envelope_=(1.f-pole_)*power+pole_*envelope_;
        const bool emit=phase_==0;
        phase_=(phase_+1)%AppleDynamicsDetail::DetectorDecimation;
        if(emit)return 10.f*std::log10(envelope_);
        return std::nullopt;
    }
    // Algorithm >=2 reset constant at AudioDSP 0x5B0B1C / 0x51C16C.
    void Reset() {left_.Reset();right_.Reset();envelope_=AppleDynamicsDetail::FrontEndInitialPower;phase_=0;}
    float Power() const {return envelope_;}
private:
    AppleDynamicsDetail::KWeighting left_,right_;
    float pole_,envelope_=AppleDynamicsDetail::FrontEndInitialPower;
    unsigned phase_=0;
};

// 0x383800 / 0x4FC380 / 0x4FC4B0, main histogram mode 0, algorithm 2,
// voice-activity input disabled (the supplied headphone preset). Input is the
// 0.8-second moving average POWER, sampled at 48000/4096 Hz. This class does
// not implement the outer detector's transient-triggered histogram shift.
class AppleNormalizerHistory48 {
public:
    AppleNormalizerHistory48() {
        for(std::size_t i=0;i<energy_.size();++i)
            energy_[i]=std::exp((-100.f+float(i)*.1f+.691f)*.23025851f);
        Reset(-15);
    }
    void Reset(float initialDb) {
        if(!std::isfinite(initialDb)||initialDb< -100||initialDb>0)
            throw std::invalid_argument("Unsupported histogram seed");
        level_=initialDb;average_= .00000010000002f;
        averagePole_=std::exp(-1.f/rate);counts_.fill(0);
        const auto center=Bin(initialDb);
        // Preserve the native unsigned lower-bound guard in 0x4FC380.
        if(center>=5)for(std::size_t i=center-5;i<=center+5;++i)
            counts_[std::min(i,std::size_t(1000))]=1;
    }
    float Process(float power) {
        if(!std::isfinite(power)||power<0)
            throw std::invalid_argument("Invalid histogram power");
        const float inputDb=PowerDb(power)-.691f;
        if(inputDb<=-70)return level_; // algorithm 2: silence freezes history
        average_=power*(1.f-averagePole_)+average_*averagePole_;
        const auto gate=Bin(PowerDb(average_)-20.f-.691f);
        counts_[Bin(inputDb)]+=1;
        float weight=0,sum=0;
        for(std::size_t i=gate;i<counts_.size();++i) {
            weight+=counts_[i];sum+=counts_[i]*energy_[i];
        }
        if(weight>1.e-20f)level_=PowerDb(sum/weight)-.691f;
        const auto pivot=Bin(level_);
        float above=1.e-20f,below=1.e-20f;
        for(std::size_t i=pivot+1;i<counts_.size();++i)above+=counts_[i];
        for(std::size_t i=0;i<pivot;++i)below+=counts_[i];
        const float skew=std::clamp(20.f*std::log10(std::abs(above/below)+1.e-6f)/-10.f,0.f,1.f);
        const float square=skew*skew;
        const float decaySeconds=(1.f-square)*5.f+2.f*square;
        averagePole_=std::exp(-1.f/(rate*((square+(1.f-square))*1000.f)/1000.f));
        const float decay=std::exp(-1.f/(rate*(decaySeconds*1000.f)/1000.f));
        for(auto& count:counts_)count*=decay;
        return level_;
    }
    float Level() const {return level_;}
    void ShiftDown() {
        // 0x51C64C moves 986 histogram bins down by 15 and clears the top 15.
        std::move(counts_.begin()+15,counts_.end(),counts_.begin());
        std::fill(counts_.end()-15,counts_.end(),0);
        level_-=1.5f;
    }
private:
    static constexpr float rate=float(Runtime::SampleRate)/4096.f;
    static float PowerDb(float power) {return 10.f*std::log10(std::abs(power)+1.e-20f);}
    static std::size_t Bin(float db) {
        const auto rounded=std::size_t(std::round(std::max((db+100.f)*10.01f,0.f)));
        return rounded?std::min(rounded,std::size_t(1001))-1:0;
    }
    std::array<float,1001> energy_{},counts_{};
    float level_=0,average_=0,averagePole_=0;
};

// Algorithm-2, weighting-0 detector arbitration from 0x51C64C. Inputs are
// the 750 Hz front-end levels and the already delayed/expanded history levels
// at 93.75 Hz. History scheduling and transient corrections remain upstream.
// Preserve native render-call boundaries: the fast envelope updates ONCE per
// block. Splitting a block changes its response and is not an equivalent call.
class AppleNormalizerArbitration48 {
public:
    AppleNormalizerArbitration48() {Reset(-15);}
    void Reset(float seed) {
        if(!std::isfinite(seed))throw std::invalid_argument("Invalid detector seed");
        median_.fill(seed);sorted_.fill(seed);cursor_=phase_=0;
        slow_=fast_=seed;adaptationMs_=1000;heldSlow_=0;
        gatedHistory_=previousProbe_=0;previousAbove_=false;
    }
    std::size_t HistorySamplesNeeded(std::size_t levelCount) const {
        const std::size_t first=(8-phase_)%8;
        return levelCount>first?1+(levelCount-1-first)/8:0;
    }
    // References are native meter/state values at +9792 and +9800, not an
    // invented continuously updated RMS. Native reset and collection policy
    // are modeled by AppleLoudnessNormalizer48.
    void Process(std::span<const float> levels,std::span<const float> history,
                 float historyReference,float slowReference,std::span<float> output) {
        if(output.size()!=levels.size()||history.size()!=HistorySamplesNeeded(levels.size()))
            throw std::invalid_argument("Normalizer arbitration stream length mismatch");
        if(!std::isfinite(historyReference)||!std::isfinite(slowReference)
           ||!std::all_of(levels.begin(),levels.end(),[](float v){return std::isfinite(v);})
           ||!std::all_of(history.begin(),history.end(),[](float v){return std::isfinite(v);}))
            throw std::invalid_argument("Nonfinite arbitration input");
        if(levels.empty())return;
        const float peak=*std::max_element(levels.begin(),levels.end())-11.f;
        const float rate=float(Runtime::SampleRate)/float(levels.size()); // native +300 / count
        if(peak>-70)adaptationMs_+=(1.f-adaptationMs_)*100.f/rate;
        const float delta=fast_-std::max(historyReference,slowReference);
        const float relative=1.f-std::clamp(delta,0.f,12.f)/12.f;
        const float timeMs=std::max(relative*relative*99.f+1.f,adaptationMs_);
        const float release=1.f-std::exp(-1.f/(rate*timeMs/1000.f));
        if(peak>fast_)fast_=peak;
        else if(peak+10.f<fast_)fast_+=(peak+10.f-fast_)*release;
        std::size_t hi=0;
        for(std::size_t i=0;i<levels.size();++i) {
            if(phase_==0) {
                const float median=InsertMedian(levels[i])-5.f;
                if(median>slow_)slow_=median;
                else if(median+5.f<slow_)slow_+=(median+5.f-slow_)*slowRelease_;
                const float rawHistory=history[hi++],probe=levels[i]-2.f;
                float next=rawHistory;
                if(rawHistory>=gatedHistory_&&probe<=rawHistory) {
                    if(previousAbove_)next=std::min(rawHistory,previousProbe_);
                    else next=gatedHistory_+(rawHistory-gatedHistory_)*historyRelease_;
                }
                gatedHistory_=next;previousProbe_=probe;previousAbove_=probe>rawHistory;
                heldSlow_=std::max(gatedHistory_,slow_);
            }
            output[i]=std::max(fast_,heldSlow_);
            phase_=(phase_+1)%8;
        }
    }
    float SlowLevel() const {return slow_;}
    float FastLevel() const {return fast_;}
    void ShiftHistoryDown() {gatedHistory_-=1.5f;heldSlow_-=3.f;}
private:
    float InsertMedian(float level) {
        const float old=median_[cursor_];median_[cursor_]=level;cursor_=(cursor_+1)%median_.size();
        // Native storage has 96 sorted entries but a 95-entry FIFO. Exactly
        // one seed remains in the multiset; lower median is sorted index 47.
        const auto removed=std::lower_bound(sorted_.begin(),sorted_.end(),old);
        std::move(removed+1,sorted_.end(),removed);
        const auto end=sorted_.end()-1;
        const auto at=std::lower_bound(sorted_.begin(),end,level);
        std::move_backward(at,end,sorted_.end());*at=level;
        return sorted_[47];
    }
    std::array<float,95> median_{};
    std::array<float,96> sorted_{};
    std::size_t cursor_=0,phase_=0;
    float slow_=0,fast_=0,adaptationMs_=1000,heldSlow_=0;
    float gatedHistory_=0,previousProbe_=0;
    bool previousAbove_=false;
    const float slowRelease_=1.f-std::exp(-1.f/((float(Runtime::SampleRate)/512.f)*2316.f/1000.f));
    const float historyRelease_=1.f-std::exp(-1.f/(750.f*1.e10f/1000.f));
};

// Recovered output half of 0x51C64C: curve -> exp -> hold 64 -> type-6
// 200 Hz lowpass -> linked stereo gain after 144-frame (3 ms) audio delay.
// Caller must supply FINAL detector levels, after native fast/slow/histogram
// arbitration. Feeding raw front-end levels would be a different compressor.
class AppleNormalizerGainStage48 {
public:
    static constexpr std::size_t latency=144;
    explicit AppleNormalizerGainStage48(const std::filesystem::path& preset):curve_(preset) {
        // 0x4EEF54 case 6: coefficient design in double, then float storage.
        const double k=1.0/std::tan(200.0*3.141592653589793/double(Runtime::SampleRate));
        filter_.b0=filter_.b1=float(1.0/(k+1.0));
        filter_.a1=float((1.0-k)/(k+1.0));
        Reset(-15);
    }
    void Reset(float initialDetectorDb) {
        heldGain_=std::exp(curve_.GainDb(initialDetectorDb)*.115129255f);
        filter_.Reset(heldGain_);delay_.fill({0,0});cursor_=phase_=0;
    }
    bool NeedsDetectorLevel() const {return phase_==0;}
    // One detector value is consumed at sample 0,64,128,...; mandatory cadence
    // prevents silently holding stale values or dropping a detector sample.
    std::array<float,2> Process(float left,float right,std::optional<float> detectorDb) {
        if(detectorDb.has_value()!=NeedsDetectorLevel())
            throw std::invalid_argument("Normalizer detector cadence mismatch");
        if(detectorDb)heldGain_=std::exp(curve_.GainDb(*detectorDb)*.115129255f);
        const float gain=filter_.Process(heldGain_);
        const auto delayed=delay_[cursor_];delay_[cursor_]={left,right};
        cursor_=(cursor_+1)%latency;phase_=(phase_+1)%AppleDynamicsDetail::DetectorDecimation;
        return {delayed[0]*gain,delayed[1]*gain};
    }
private:
    AppleNormalizerCurve curve_;
    AppleDynamicsDetail::Biquad filter_{0,0,0,0,0};
    std::array<std::array<float,2>,latency> delay_{};
    std::size_t cursor_=0,phase_=0;
    float heldGain_=1;
};
}
