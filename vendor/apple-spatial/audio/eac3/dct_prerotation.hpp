#pragma once
#include <span>
#include <cmath>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// vDSP out-of-place DCT-IV pre-rotation, sub_190429144. Twiddles are supplied
// as N/2 cosines followed by N/2 sines. Their generation is not reproduced here.
inline void PreRotateDct(std::span<const float> input,std::span<const float> twiddles,
    std::span<float> output) {
    const auto n=input.size(),half=n/2;
    if((n!=128 && n!=256) || twiddles.size()!=n || output.size()!=n)
        throw std::invalid_argument("Invalid DCT pre-rotation dimensions");
    for(std::size_t i=0;i<half;++i) {
        const float real=input[2*i],imag=input[n-1-2*i];
        const float cosine=twiddles[i],sine=twiddles[half+i];
        const float imagProduct=imag*sine,realProduct=real*(-sine);
        output[i]=std::fma(cosine,real,imagProduct);
        output[half+i]=std::fma(cosine,imag,realProduct);
    }
}
}
