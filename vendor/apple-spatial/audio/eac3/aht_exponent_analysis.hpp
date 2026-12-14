#pragma once
#include <bit>
#include <cstdint>
#include <span>

namespace MagicAapSpatial::Eac3 {
// Optional exmd_unpblkaht exponent-contour state (native state+224).
// The second word is also BED's decorrelation variance-context flag. It
// controls target variance smoothing, not AHT enablement or quantization.
struct AhtExponentAnalysis {
    bool enabled{};
    std::int32_t state{};
};
inline void UpdateAhtExponentAnalysis(AhtExponentAnalysis& analysis,
    int channelKind,std::span<const std::int16_t> exponents) {
    if(!analysis.enabled || channelKind!=1)return;
    std::uint32_t energy=0,weighted=0;
    for(std::size_t i=1;i<exponents.size();++i) {
        const auto psd=std::int16_t(3072-int(exponents[i-1])*128);
        const auto delta=std::int16_t(int(exponents[i])-int(exponents[i-1]));
        const int magnitude=delta<0?-int(delta):int(delta);
        energy+=std::uint32_t(psd);
        weighted+=std::uint32_t(magnitude*int(psd));
    }
    // Native SCVTF #31, with 32-bit wrapping accumulation before conversion.
    constexpr float Scale=0x1p-31f;
    const float numerator=float(std::bit_cast<std::int32_t>(weighted))*Scale;
    const auto denominator=std::bit_cast<std::int32_t>(energy)>0
        ?std::bit_cast<std::int32_t>(energy*2u):32767;
    const float base=float(denominator)*Scale;
    if(analysis.state) {
        if(numerator<base*0.4f)analysis.state=0;
    } else if(numerator>base*0.45f)analysis.state=1;
}
}
