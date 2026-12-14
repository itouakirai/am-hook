#pragma once
#include <algorithm>
#include <bit>
#include <cmath>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// exmd_denorm 0x388D74. Input mantissas are already float values; conversion
// from the integer decoder slots is a separate upstream operation.
inline void DenormalizeCoefficients(int start,int end,
    std::span<const std::int16_t> exponents,std::span<const float> mantissas,
    float gainMantissa,std::int16_t gainExponent,std::int16_t& scaleState,
    std::span<float,256> output) {
    if(start<0 || (start&1) || end<start || end>256 || exponents.size()<std::size_t(end) ||
       mantissas.size()<std::size_t(end))
        throw std::invalid_argument("Invalid coefficient denormalization range");
    const auto adjusted=std::int16_t(int(scaleState)+(gainMantissa==0.5f)-int(gainExponent));
    scaleState=std::int16_t(std::clamp(int(adjusted),0,3));
    for(int i=start;i<end;++i) {
        const int shift=std::min(int(exponents[i])-int(gainExponent),31);
        // Preserve native exponent-field construction, including wrap semantics.
        const float scale=std::bit_cast<float>(0x3f800000u-(std::uint32_t(shift)<<23));
        const float product=gainMantissa*mantissas[i];
        const float value=product*scale;
        output[i]=std::fmin(value < -1.0f ? -1.0f : value,1.0f);
    }
    std::fill(output.begin()+end,output.end(),0.0f);
}
}
