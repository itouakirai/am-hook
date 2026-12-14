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
#include "control_freak_parameters.hpp"
#include "control_freak_peak_detector.hpp"
namespace MagicAapSpatial {
// Two parallel two-section filters at 12 kHz, followed by vector magnitude.
// AudioDSP 0x3A89F4 / 0x51B784 / 0x50621C. Coefficients are float values
// at 0x5CD95C/0x5CD984 plus the two packed constants in 0x3A89F4.
// This is a detector, not an audio-output filter or a complete limiter.
class AppleLimiterMagnitude12 {
public:
    float Process(float input) {
        const float a=a2_.Process(a1_.Process(input));
        const float b=b2_.Process(b1_.Process(input));
        return std::sqrt(a*a+b*b);
    }
    void Reset() {a1_.Reset();a2_.Reset();b1_.Reset();b2_.Reset();}
private:
    AppleDynamicsDetail::Biquad a1_{.9465699791908264f,-1.9463000297546387f,1.f,
                                  -1.9463200569152832f,.9465699791908264f};
    AppleDynamicsDetail::Biquad a2_{.06338000297546387f,-.8377400040626526f,1.f,
                                  -.8377400040626526f,.06338000297546387f};
    AppleDynamicsDetail::Biquad b1_{-.26050201058387756f,.025690000504255295f,1.f,
                                  .025690000504255295f,-.026050200685858727f};
    AppleDynamicsDetail::Biquad b2_{1.1058000326156616f,-2.372999906539917f,1.2699999809265137f,
                                  -1.868499994277954f,.8706859946250916f};
};

// 48 kHz stereo -> SUM (0x510A70) -> 32-tap FIR /4 (0x4F62B4) ->
// magnitude at 12 kHz -> sample selection /10 (0x4F5BD8), yielding 1200 Hz.
// 0x370C5C initializes FIR remainder to factor-1: first output is at input
// sample ZERO, not sample 3. Factor-10 selection also starts at zero.
// Return values feed AppleLimiterReleaseSelector48. Do not feed this class
// rectified samples: phase cancellation in L+R is part of the native path.
class AppleLimiterSidechain48 {
public:
    std::optional<float> Process(float left,float right) {
        if(!std::isfinite(left)||!std::isfinite(right)||!std::isfinite(left+right))
            throw std::invalid_argument("Nonfinite limiter input sum");
        history_[cursor_]=left+right;
        std::optional<float> result;
        if(phase4_==0) {
            float filtered=0;
            for(std::size_t k=0;k<taps_.size();++k)
                filtered+=taps_[k]*history_[(cursor_+history_.size()-k)%history_.size()];
            const float magnitude=magnitude_.Process(filtered);
            if(phase10_==0)result=magnitude;
            phase10_=(phase10_+1)%10;
        }
        cursor_=(cursor_+1)%history_.size();phase4_=(phase4_+1)%4;
        return result;
    }
    void Reset() {history_.fill(0);magnitude_.Reset();cursor_=phase4_=phase10_=0;}
private:
    AppleLimiterMagnitude12 magnitude_;
    std::array<float,32> history_{};
    std::size_t cursor_=0,phase4_=0,phase10_=0;
    // 0x5A9DEC; native setup reverses these for a forward dot product.
    // The causal scalar convolution here uses original table order.
    static constexpr std::array<float,32> taps_{
        .0004920699284411967f,-.0007719503482803702f,-.0033215414732694626f,-.008065648376941681f,
        -.014786122366786003f,-.022190695628523827f,-.02780645340681076f,-.0283405352383852f,
        -.020507056266069412f,-.0021319263614714146f,.026811009272933006f,.06362766027450562f,
        .10308828949928284f,.13842910528182983f,.16294525563716888f,.17171888053417206f,
        .16294525563716888f,.13842910528182983f,.10308828949928284f,.06362766027450562f,
        .026811009272933006f,-.0021319263614714146f,-.020507056266069412f,-.0283405352383852f,
        -.02780645340681076f,-.022190695628523827f,-.014786122366786003f,-.008065648376941681f,
        -.0033215414732694626f,-.0007719503482803702f,.0004920699284411967f,0.f};
};

// Adaptive release selector from 0x3A5EB0 / 0x5183EC. Input is the native
// prefiltered, decimated mono sidechain at 1200 Hz, NOT raw stereo PCM.
// 0x386B28 mode 1 configures 30 ms / 36 samples; 0x4FCB10 averages squared
// samples with a double running sum and adds 1e-10 (no square root).
class AppleLimiterReleaseSelector48 {
    static constexpr std::size_t PowerWindowSamples=36;
    static constexpr unsigned UpwardCrossingHoldSamples=10;
    static constexpr float RisingPowerRatio=1.778279423713684f, FallingPowerRatio=.5623413324356079f;
    static constexpr float FastReleaseMs=270.f, SlowReleaseMs=10000.f;
public:
    void Reset() {power_.fill(0);cursor_=0;sum_=0;reference_=0;hold_=0;}
    float Process(float sidechain) {
        if(!std::isfinite(sidechain))throw std::invalid_argument("Nonfinite limiter sidechain");
        const float square=sidechain*sidechain;
        sum_=sum_-power_[cursor_]+square;power_[cursor_]=square;
        cursor_=(cursor_+1)%power_.size();
        const float power=float(sum_*double(1.f/float(PowerWindowSamples))+1.e-10);
        if(power>reference_*RisingPowerRatio) {
            reference_=power;hold_+=UpwardCrossingHoldSamples;
        } else if(power<reference_*FallingPowerRatio)reference_=power;
        // Native hold increments accumulate on upward threshold crossings;
        // a downward crossing updates the reference but does not clear hold.
        if(hold_) {--hold_;return fast_;}
        return slow_;
    }
    unsigned RemainingHold() const {return hold_;}
    static float FastCoefficient() {return 1.f-std::exp(-1.f/(float(Runtime::SampleRate)*FastReleaseMs/1000.f));}
    static float SlowCoefficient() {return 1.f-std::exp(-1.f/(float(Runtime::SampleRate)*SlowReleaseMs/1000.f));}
private:
    std::array<float,PowerWindowSamples> power_{};
    std::size_t cursor_=0;
    double sum_=0;
    float reference_=0;
    unsigned hold_=0;
    const float fast_=FastCoefficient(),slow_=SlowCoefficient();
};

// Complete adaptive-release CONTROL path, not the audio/gain envelope.
// 0x3A5EB0 uses four ones at 0x5A9E6C and ten ones at 0x5A9E7C for
// polyphase expansion (0x4F60A0). One tap per phase means sample hold,
// first /10 back to 12 kHz and then /4 back to 48 kHz: 40 input frames.
// Feed the same preprocessed PCM used by the native limiter detector.
class AppleLimiterReleaseControl48 {
public:
    float Process(float left,float right) {
        if(const auto magnitude=sidechain_.Process(left,right))
            held_=selector_.Process(*magnitude);
        return held_;
    }
    void Reset() {sidechain_.Reset();selector_.Reset();held_=0;}
private:
    AppleLimiterSidechain48 sidechain_;
    AppleLimiterReleaseSelector48 selector_;
    float held_=0;
};

// Pre-envelope target only, from 0x3A64CC / 0x5183EC. A complete limiter also
// needs native adaptive release, gain split, normalized sine FIR, and delay.
class AppleLimiterTarget48 {
public:
    explicit AppleLimiterTarget48(const AppleLimiterParameters& p):peak_(p.truePeak) {
        threshold_=std::exp((p.thresholdDb-.00002f)*.115129255f);
        lookahead_=std::size_t(std::round(double(Runtime::SampleRate)*double(p.lookaheadMs)/1000.0));
        const auto release=std::size_t(std::round(double(Runtime::SampleRate)*double(p.releaseMs)/1000.0));
        window_.resize(((lookahead_+release)&~std::size_t(1))+2);
    }
    float Process(float left,float right) {
        return ProcessPeak(peak_.Process(left,right));
    }
    float ProcessPeak(float peak) {
        window_[cursor_]=peak;cursor_=(cursor_+1)%window_.size();
        return threshold_/std::max(threshold_,*std::max_element(window_.begin(),window_.end()));
    }
    float Threshold() const {return threshold_;}
    void Reset() {peak_.Reset();std::fill(window_.begin(),window_.end(),0);cursor_=0;}
    std::size_t WindowFrames() const {return window_.size();}
    std::size_t LookaheadFrames() const {return lookahead_;}
    // 0x5110D8: normalization uses the sum of single-precision sine taps.
    std::vector<float> GainWindow() const {
        std::vector<float> result(lookahead_);float sum=0;
        for(std::size_t i=0;i<result.size();++i) {
            result[i]=float(std::sin(double(i+1)*3.141592653589793/double(result.size()+1)));
            sum+=result[i];
        }
        for(auto& x:result)x/=sum;
        return result;
    }
private:
    AppleLimiterPeak48 peak_;
    std::vector<float> window_;
    std::size_t cursor_=0,lookahead_=0;
    float threshold_=1;
};


}
