#pragma once
#include "loudness_normalizer.hpp"
#include "spatial_dynamics_route_gain.hpp"
#include "control_freak_limiter.hpp"

namespace MagicAapSpatial {
// Portable host adapter, not an Apple DSP class.
// Stable native-sized render calls regardless of the decoder/device callback
// sizes. One block of transport latency is explicit, not attributed to Apple.
// The Windows player has no live macOS route volume, so it uses a neutral 0 dB
// gain pair unless an explicit diagnostic value is supplied.
class HeadphoneDynamicsPipeline48 {
public:
    static constexpr std::size_t block=512;
    explicit HeadphoneDynamicsPipeline48(const std::filesystem::path& assets,float deviceDb=SpatialDynamicsRouteGain::PlayerFallbackVolumeDb,bool bypassNormalizer=false,bool bypassLimiter=false)
        :normalizer_(assets/"aufx-ldnm-appl-headphone.aupreset"),
         limiter_(AppleLimiterParameters::Load(assets/"aufx-cfrk-appl-headphone.aupreset")),bypassNormalizer_(bypassNormalizer),bypassLimiter_(bypassLimiter) {
        // AudioToolbox 0x195CC5D6C, normal (not Late Night) route.
        // This is device dB from HAL, not player volume or a slider percentage.
        if(!std::isfinite(deviceDb)||deviceDb>0.f)
            throw std::invalid_argument("Expected finite headphone device dB <= 0");
        const auto gains=SpatialDynamicsRouteGain::FromSystemVolume(deviceDb);
        preGain_=gains.PreLinear();postGain_=gains.PostLinear();
    }
    std::size_t LatencyFrames() const {return block+(bypassNormalizer_?0:AppleLoudnessNormalizer48::latency)+(bypassLimiter_?0:limiter_.LatencyFrames());}
    void Reset() {
        normalizer_.Reset();limiter_.Reset();cursor_=0;
        left_.fill(0);right_.fill(0);outLeft_.fill(0);outRight_.fill(0);
    }
    void Process(float* left,float* right,std::size_t frames) {
        for(std::size_t i=0;i<frames;++i) {
            left_[cursor_]=left[i];right_[cursor_]=right[i];
            left[i]=outLeft_[cursor_];right[i]=outRight_[cursor_];
            if(++cursor_==block) {
                for(std::size_t j=0;j<block;++j){left_[j]*=preGain_;right_[j]*=preGain_;}
                if(!bypassNormalizer_)normalizer_.Process(left_,right_);
                if(!bypassLimiter_)limiter_.Process(left_,right_);
                for(std::size_t j=0;j<block;++j){left_[j]*=postGain_;right_[j]*=postGain_;}
                outLeft_=left_;outRight_=right_;cursor_=0;
            }
        }
    }
private:
    AppleLoudnessNormalizer48 normalizer_;
    AppleControlFreakLimiter48 limiter_;
    std::array<float,block> left_{},right_{},outLeft_{},outRight_{};
    std::size_t cursor_=0;
    float preGain_=1.f,postGain_=1.f;
    bool bypassNormalizer_=false,bypassLimiter_=false;
};
}
