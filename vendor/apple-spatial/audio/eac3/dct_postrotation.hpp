#pragma once
#include <span>
#include <cmath>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// Aligned, unit-stride vDSP_zvcmul path used by DCT-IV. Input is split
// complex FFT output; twiddles contain cosine then sine. Buffers are distinct.
inline void PostRotateDct(std::span<const float> fft,std::span<const float> twiddles,
    std::span<float> output) {
    const auto n=fft.size(),half=n/2;
    if((n!=128 && n!=256) || twiddles.size()!=n || output.size()!=n)
        throw std::invalid_argument("Invalid DCT post-rotation dimensions");
    for(std::size_t i=0;i<half;++i) {
        const float real=fft[i],imag=fft[half+i],cosine=twiddles[i],sine=twiddles[half+i];
        const float realProduct=imag*sine,imagProduct=imag*(-cosine);
        output[2*i]=std::fma(cosine,real,realProduct);
        output[n-1-2*i]=std::fma(sine,real,imagProduct);
    }
}
}
