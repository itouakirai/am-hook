#pragma once
#include "coupling_coordinates.hpp"
#include <algorithm>
#include <bit>

namespace MagicAapSpatial::Eac3 {
namespace detail {
inline CouplingCoordinate MultiplyCoupling(std::int16_t exponent,std::int16_t mantissa,
    int coordinateExponent,std::int16_t coordinateMantissa) {
    const auto product=std::min(std::int32_t(mantissa)*coordinateMantissa,std::int32_t(0x3fffffff));
    if(!product)return {24,0};
    const auto magnitude=std::uint32_t(product)^(product<0?0xffffffffu:0u);
    const auto shift=unsigned(std::countl_zero(magnitude)-2);
    const auto scaled=std::uint16_t((std::uint32_t(product)<<shift)>>15);
    return {std::bit_cast<std::int16_t>(std::uint16_t(int(exponent)+coordinateExponent+int(shift))),
        std::bit_cast<std::int16_t>(scaled)};
}
inline void ValidateCouplingBuffers(unsigned end,std::span<const std::int16_t> exponents,
    std::span<const std::int16_t> mantissas,std::span<std::int16_t> outExponents,std::span<std::int16_t> outMantissas) {
    if(end>256 || exponents.size()<end || mantissas.size()<end || outExponents.size()<end || outMantissas.size()<end)
        throw std::invalid_argument("Invalid coupling spectral buffer");
}
}
// Ordinary branch of chnd_decblk 0x39CB74. Coordinates are already expanded
// across merged 12-bin bands by UnpackCouplingCoordinates.
inline void ReconstructCoupling(unsigned start,unsigned end,unsigned startBand,
    std::span<const CouplingCoordinate> coordinates,std::span<const std::int16_t> exponents,
    std::span<const std::int16_t> mantissas,std::span<std::int16_t> outExponents,std::span<std::int16_t> outMantissas) {
    detail::ValidateCouplingBuffers(end,exponents,mantissas,outExponents,outMantissas);
    if(start>=end || startBand>coordinates.size() || (end-start+11)/12>coordinates.size()-startBand)
        throw std::invalid_argument("Invalid coupling reconstruction bands");
    for(unsigned i=start;i<end;++i) {
        const auto c=coordinates[startBand+(i-start)/12];
        const auto v=detail::MultiplyCoupling(exponents[i],mantissas[i],int(c.exponent)-3,c.mantissa);
        outExponents[i]=v.exponent;outMantissas[i]=v.mantissa;
    }
}
// Enhanced branch amplitude expansion only. Phase/decorrelation and enhanced
// metadata parsing are separate stages and are not implied by this helper.
inline void ReconstructEnhancedCoupling(std::span<const unsigned> boundaries,
    std::span<const unsigned> amplitudes,std::span<const std::int16_t> exponents,
    std::span<const std::int16_t> mantissas,std::span<std::int16_t> outExponents,std::span<std::int16_t> outMantissas) {
    if(amplitudes.size()>22 || boundaries.size()!=amplitudes.size()+1)
        throw std::invalid_argument("Invalid enhanced coupling bands");
    detail::ValidateCouplingBuffers(boundaries.back(),exponents,mantissas,outExponents,outMantissas);
    for(std::size_t b=0;b<amplitudes.size();++b)
        if(amplitudes[b]>=32 || boundaries[b]>boundaries[b+1])
            throw std::invalid_argument("Invalid enhanced coupling amplitude or boundary");
    constexpr std::array<std::int16_t,4> amplitudeMantissas{16384,27648,23552,19456};
    for(std::size_t b=0;b<amplitudes.size();++b) {
        const auto index=amplitudes[b];
        const auto mantissa=index==31?std::int16_t(0):amplitudeMantissas[index%4];
        const int exponent=index==31?24:(int(index)+3)/4-1;
        for(unsigned i=boundaries[b];i<boundaries[b+1];++i) {
            const auto v=detail::MultiplyCoupling(exponents[i],mantissas[i],exponent,mantissa);
            outExponents[i]=v.exponent;outMantissas[i]=v.mantissa;
        }
    }
}
}
