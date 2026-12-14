#pragma once
#include "lfe_transform_tables.hpp"
#include <bit>
#include <span>

namespace MagicAapSpatial::Eac3 {
// bed_decfrm's dedicated LFE synthesis branch. This directly constructs the
// overlap input from seven nonzero spectral bins, bypassing the general DCT.
inline void TransformLfe(std::span<const float,256> input,std::span<float,256> output) {
    std::array<float,256> scratch;
    const auto f=[](std::uint32_t bits){return std::bit_cast<float>(bits);};
    const float baseA=input[0]*0.0015339801f,baseB=input[0]*-0.9999988f;
    for(unsigned i=0;i<64;++i) {
        const auto j=4*i;
        const float a=((baseA+input[4]*f(detail::LfeEven46[j]))+input[7]*f(detail::LfeOdd75[j]))+input[3]*f(detail::LfeOdd31[j]);
        const float b=((input[2]*f(detail::LfeEven2[2*i])+input[6]*f(detail::LfeEven46[j+2]))+input[5]*f(detail::LfeOdd75[j+2]))+input[1]*f(detail::LfeOdd31[j+2]);
        const float c=((baseB+input[4]*f(detail::LfeEven46[j+1]))+input[7]*f(detail::LfeOdd75[j+1]))+input[3]*f(detail::LfeOdd31[j+1]);
        const float d=((input[2]*f(detail::LfeEven2[2*i+1])+input[6]*f(detail::LfeEven46[j+3]))+input[5]*f(detail::LfeOdd75[j+3]))+input[1]*f(detail::LfeOdd31[j+3]);
        scratch[i]=a+b;scratch[i+64]=a-b;scratch[i+128]=c+d;scratch[i+192]=c-d;
    }
    for(unsigned i=0;i<128;++i) {
        const float c=f(detail::LfeCos[i]),s=f(detail::LfeSin[i]);
        output[i]=c*scratch[i]-s*scratch[i+128];
        output[i+128]=s*scratch[i]+c*scratch[i+128];
    }
}
}
