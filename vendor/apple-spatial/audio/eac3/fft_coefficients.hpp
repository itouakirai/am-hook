#pragma once
#include "transform_coefficients.hpp"
#include <bit>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
struct FftCoefficients {
    std::size_t count;
    std::array<float,48> middle{};
    std::array<float,192> final{};
};
// Fixed sizes used by AudioCodecs. Preserve native setup float bits instead
// of depending on the host platform's transcendental implementation.
inline constexpr FftCoefficients MakeFftCoefficients(std::size_t n) {
    if(n!=64 && n!=128)throw std::invalid_argument("Invalid FFT coefficient length");
    FftCoefficients result{n};
    for(std::size_t i=0;i<n*3/8;++i)
        result.middle[i]=std::bit_cast<float>(n==64?detail::kFftMiddle64[i]:detail::kFftMiddle128[i]);
    for(std::size_t i=0;i<n*3/2;++i)
        result.final[i]=std::bit_cast<float>(n==64?detail::kFftFinal64[i]:detail::kFftFinal128[i]);
    return result;
}
}
