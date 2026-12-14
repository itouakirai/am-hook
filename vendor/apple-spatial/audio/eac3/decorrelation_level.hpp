#pragma once
#include "decorrelation_log_table.hpp"
#include <algorithm>
#include <bit>
#include <cmath>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// bed_decfrm 0x37887C..0x3789A4. This is the native scaled log measure,
// not dBFS. It feeds the transient/decorrelation eligibility control.
inline float DecorrelationLevel(std::span<const float,3> power,unsigned first,unsigned end,unsigned scaleShift) {
    if(first>end || end>3 || scaleShift>14)throw std::invalid_argument("Invalid decorrelation level range");
    if(first==end)return 0;
    constexpr std::array<std::uint32_t,4> reciprocal{0x3f800000,0x3f800000,0x3f000000,0x3eaaaaab};
    const float weight=std::bit_cast<float>(reciprocal[end-first]);
    const float threshold=std::bit_cast<float>(0x3f800000u+(scaleShift<<24))*std::bit_cast<float>(0x3109705fu);
    float level=0;
    for(unsigned group=first;group<end;++group) {
        const float value=power[group];
        if(!std::isfinite(value) || value<0 || value>1)throw std::invalid_argument("Invalid decorrelation group power");
        float logarithm=std::bit_cast<float>(0xbf203d71u);
        if(value>threshold) {
            const int exponent=int((std::bit_cast<std::uint32_t>(value)>>23)&255)-126;
            const unsigned normalize=unsigned(std::clamp(-exponent,0,60));
            const float normalized=value*std::bit_cast<float>(0x3f800000u+(normalize<<23));
            const float centered=normalized-.5f;
            const int quantized=std::clamp(int(std::nearbyint(centered*32768.f)),-32768,32767);
            const int index=std::min(quantized>>5,511);
            if(index<0)throw std::runtime_error("Invalid decorrelation logarithm index");
            const float correction=float(normalize+2*scaleShift)*std::bit_cast<float>(0xbcb17218u);
            logarithm=std::bit_cast<float>(DecorrelationLogTable[index])+correction;
        }
        level=std::fma(logarithm,weight,level);
    }
    return level;
}
}
