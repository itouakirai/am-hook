#pragma once
#include "decorrelation_variance_tables.hpp"
#include "decorrelation_schedule.hpp"
#include <algorithm>
#include <bit>
#include <cmath>
#include <optional>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// One band of BED 0x37B1F8..0x37B348. The caller supplies the group mean,
// scaled spread and energy bias. Seed is shared in native BED state.
inline float DecorrelationTarget(float mean,float spread,float bias,unsigned band,
    std::uint32_t& seed,std::optional<float> previous={}) {
    if(band>=DecorrelationBandMap.size() || !std::isfinite(mean) || mean<-1 || mean>1)
        throw std::invalid_argument("Invalid decorrelation target input");
    float noise=0;
    for(unsigned i=0;i<12;++i) {
        seed=seed*0x91e6d6a5u+0x91e6d6a5u;
        const float normalized=std::ldexp(float(std::bit_cast<std::int32_t>(seed)),-31);
        noise+=normalized*0.00390625f;
    }
    const int quantized=std::clamp(int(std::nearbyint(mean*32768.f)),-32768,32767);
    const unsigned varianceIndex=unsigned((quantized>>8)+128);
    noise*=16.f;
    noise*=std::bit_cast<float>(DecorrelationBandVariance[DecorrelationBandMap[band]]);
    noise*=std::bit_cast<float>(DecorrelationMappedVariance[varianceIndex]);
    noise*=spread;
    noise*=64.f;
    float target=std::fma(-mean,bias,bias+mean);
    target=std::fma(-noise,bias,target+noise);
    if(previous)target=std::fma(target,0.5f,*previous*0.5f);
    return std::fmin(std::fmax(target,-1.f),1.f);
}
// BED's group-boundary history decision (0x37B2C0..0x37B318).
// Block zero reads the last frame; later group starts skip smoothing.
inline std::optional<float> DecorrelationTargetHistory(unsigned block,unsigned groupFirst,
    float previousFrame,float previousBlock) {
    if(block==0)return previousFrame;
    if(block>groupFirst)return previousBlock;
    return std::nullopt;
}
inline void GenerateDecorrelationBandTargets(std::span<float,23> targets,
    DecorrelationInterval bands,float groupMean,float spread,float bias,
    unsigned block,unsigned groupFirst,std::span<const float,23> previousFrame,
    std::span<const float,23> previousBlock,std::uint32_t& seed) {
    if(bands.first>bands.end || bands.end>23 || block>=6 || groupFirst>block)
        throw std::invalid_argument("Invalid decorrelation target schedule");
    float mean=std::clamp(groupMean*0.98f,-1.f,1.f);
    for(unsigned band=bands.first;band<bands.end;++band) {
        targets[band]=DecorrelationTarget(mean,spread,bias,band,seed,
            DecorrelationTargetHistory(block,groupFirst,previousFrame[band],previousBlock[band]));
        mean*=0.98f;
    }
}
}
