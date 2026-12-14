#pragma once
#include "synthesis_window.hpp"
#include <algorithm>
#include <cmath>
#include <span>

namespace MagicAapSpatial::Eac3 {
// woad_decode 0x382DD4, after the native transform's output permutation.
// Requires separate input, history and output buffers. History contains 128
// floats, not a full 256-sample previous PCM block. Explicit fma calls match
// ARM64 FMSUB/FMADD rounding; the separate products must not be contracted.
inline void WindowOverlap(std::span<const float,256> transformed,
    std::span<float,128> history,std::span<float,256> pcm) {
    auto clip=[](float value) {return std::fmin(value < -1.0f ? -1.0f : value,1.0f);};
    for(unsigned i=0;i<64;++i) {
        const float front=transformed[192+i],oldFront=history[i];
        const float low=SynthesisWindow[2*i],high=SynthesisWindow[255-2*i];
        const float frontProduct=front*high;
        const float historyProduct=-(high*oldFront);
        pcm[255-2*i]=clip(std::fma(-oldFront,low,frontProduct));
        pcm[2*i]=clip(std::fma(-front,low,historyProduct));
        const float back=transformed[63-i],oldBack=history[127-i];
        const float nextLow=SynthesisWindow[2*i+1],nextHigh=SynthesisWindow[254-2*i];
        const float oldProduct=nextLow*oldBack,backProduct=nextLow*back;
        pcm[254-2*i]=clip(std::fma(-back,nextHigh,oldProduct));
        pcm[2*i+1]=clip(std::fma(oldBack,nextHigh,backProduct));
    }
    std::copy_n(transformed.begin()+64,128,history.begin());
}
}
