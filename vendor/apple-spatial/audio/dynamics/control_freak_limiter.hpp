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
#include "control_freak_stages.hpp"
namespace MagicAapSpatial {
// Fixed-parameter, linked stereo ControlFreak path from 0x5183EC. Optional
// highpass/saturation and parameter automation are outside this configuration.
// Block boundaries matter for the native .99 envelope/idle optimizations.
class AppleControlFreakLimiter48 {
    static constexpr float UnityGainIdleThreshold=.99f;
public:
    static constexpr std::size_t maxBlock=512;
    explicit AppleControlFreakLimiter48(const AppleLimiterParameters& p)
        :peak_(p.truePeak),target_(p),taps_(target_.GainWindow()),
         gainHistory_((taps_.size()+3)&~std::size_t(3)),delay_(target_.LookaheadFrames()),
         minimumFast_(std::exp(-p.minFastGainDb*.115129255f)) {
        if(delay_.empty()||!std::isfinite(minimumFast_)||minimumFast_<=0||minimumFast_>1)
            throw std::invalid_argument("Unsupported limiter configuration");
    }
    std::size_t LatencyFrames() const {return delay_.size();}
    void Reset() {
        peak_.Reset();target_.Reset();release_.Reset();
        std::fill(gainHistory_.begin(),gainHistory_.end(),0);
        std::fill(delay_.begin(),delay_.end(),std::array<float,2>{0,0});
        gainCursor_=delayCursor_=0;slow_=1;slowActive_=true;idle_=false;
    }
    void Process(std::span<float> left,std::span<float> right) {
        if(left.size()!=right.size()||left.size()>maxBlock)
            throw std::invalid_argument("Limiter render block must have equal channels and at most 512 frames");
        for(std::size_t i=0;i<left.size();++i)
            if(!std::isfinite(left[i])||!std::isfinite(right[i])||!std::isfinite(left[i]+right[i]))
                throw std::invalid_argument("Nonfinite limiter block");
        if(left.empty())return;
        std::array<float,maxBlock> peaks{},gain{},slowTargets{},coefficients{};
        float largest=0;
        for(std::size_t i=0;i<left.size();++i) {
            peaks[i]=peak_.Process(left[i],right[i]);largest=std::max(largest,peaks[i]);
        }
        if(largest>target_.Threshold())idle_=false;
        if(!idle_) {
            float smallestSlowTarget=1;
            for(std::size_t i=0;i<left.size();++i) {
                const float t=target_.ProcessPeak(peaks[i]);
                slowTargets[i]=std::clamp(t/minimumFast_,0.f,1.f);
                smallestSlowTarget=std::min(smallestSlowTarget,slowTargets[i]);
                gain[i]=std::clamp(t,minimumFast_,1.f);
                coefficients[i]=release_.Process(left[i],right[i]);
            }
            bool smoothSlow=false;
            if(smallestSlowTarget<UnityGainIdleThreshold) {slowActive_=true;smoothSlow=true;}
            else if(slow_<=UnityGainIdleThreshold)smoothSlow=slowActive_;
            else slowActive_=false;
            for(std::size_t i=0;i<left.size();++i) {
                float s=slowTargets[i];
                if(smoothSlow) {
                    slow_=s>=slow_?slow_+(s-slow_)*coefficients[i]:s;
                    s=slow_;
                }
                gainHistory_[gainCursor_]=gain[i]*s;
                float smoothed=0;
                for(std::size_t k=0;k<taps_.size();++k)
                    smoothed+=taps_[k]*gainHistory_[(gainCursor_+gainHistory_.size()-k)%gainHistory_.size()];
                gain[i]=smoothed;gainCursor_=(gainCursor_+1)%gainHistory_.size();
            }
        }
        for(std::size_t i=0;i<left.size();++i) {
            const auto old=delay_[delayCursor_];delay_[delayCursor_]={left[i],right[i]};
            delayCursor_=(delayCursor_+1)%delay_.size();
            const float g=idle_?1.f:gain[i];left[i]=old[0]*g;right[i]=old[1]*g;
        }
        if(!idle_&&*std::min_element(gain.begin(),gain.begin()+left.size())>UnityGainIdleThreshold) {
            float delayedPeak=0;
            for(const auto& sample:delay_)delayedPeak=std::max({delayedPeak,std::abs(sample[0]),std::abs(sample[1])});
            if(delayedPeak<=target_.Threshold())idle_=true;
        }
    }
private:
    AppleLimiterPeak48 peak_;
    AppleLimiterTarget48 target_;
    AppleLimiterReleaseControl48 release_;
    std::vector<float> taps_,gainHistory_;
    std::vector<std::array<float,2>> delay_;
    std::size_t gainCursor_=0,delayCursor_=0;
    float minimumFast_,slow_=1;
    bool slowActive_=true,idle_=false;
};
}
