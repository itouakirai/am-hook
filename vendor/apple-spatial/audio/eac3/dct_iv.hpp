#pragma once
#include "complex_fft.hpp"
#include "fft_coefficients.hpp"
#include "dct_prerotation.hpp"
#include "dct_postrotation.hpp"

namespace MagicAapSpatial::Eac3 {
// Default vDSP DCT-IV path, with fixed native setup coefficient bits.
template<std::size_t N> class DctIV {
    static_assert(N==128 || N==256);
    FftCoefficients fft_=MakeFftCoefficients(N/2);
    std::array<float,N> rotation_{};
public:
    constexpr DctIV() {
        for(std::size_t i=0;i<N;++i)
            rotation_[i]=std::bit_cast<float>(N==128?detail::kDctRotation128[i]:detail::kDctRotation256[i]);
    }
    void Execute(std::span<const float,N> input,std::span<float,N> output) const {
        std::array<float,N> scratch{};
        PreRotateDct(input,rotation_,scratch);
        ForwardComplexFft(std::span(scratch).first(N/2),std::span(scratch).subspan(N/2),
            std::span(fft_.middle).first(3*N/16),std::span(fft_.final).first(3*N/4));
        PostRotateDct(scratch,rotation_,output);
    }
};
}
