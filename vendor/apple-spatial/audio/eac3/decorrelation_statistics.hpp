#pragma once
#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
struct DecorrelationStatistics {float mean=0,halfDeviation=0;};
// Active low-band correlations in block-major/band-major order. BED reads
// up to three lookbehind bands over a group of at most six blocks.
inline DecorrelationStatistics MeasureDecorrelationStatistics(std::span<const float> values) {
    constexpr std::array<std::uint32_t,19> reciprocal{
        1065353216u,1065353216u,1056964608u,1051372203u,1048576000u,
        1045220557u,1042983595u,1041385765u,1040187392u,1038323257u,
        1036831949u,1035611788u,1034594987u,1033734617u,1032997157u,
        1032358025u,1031798784u,1030811889u,1029934649u};
    if(values.size()>=reciprocal.size())throw std::invalid_argument("Too many decorrelation statistics values");
    const float weight=std::bit_cast<float>(reciprocal[values.size()]);
    float mean=0,square=0;
    for(float value:values) {
        mean=std::fma(weight,value,mean);
        square=std::fma(weight,value*value,square);
    }
    const float variance=square-mean*mean;
    return {mean,variance<0?0.f:std::sqrt(variance)*0.5f};
}
}
