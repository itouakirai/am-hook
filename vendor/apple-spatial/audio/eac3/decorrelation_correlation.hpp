#pragma once
#include <algorithm>
#include <bit>
#include <cmath>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// bed_decfrm 0x37746C..0x3775B0. Spectral correlation against the reference
// channel sum. Silent inputs return unity, matching the native default.
inline float DecorrelationCorrelation(std::span<const float> a,std::span<const float> b) {
    if(a.size()!=b.size())throw std::invalid_argument("Decorrelation correlation dimensions mismatch");
    float peakA=0,peakB=0;
    for(unsigned i=0;i<a.size();++i){peakA=std::max(peakA,std::abs(a[i]));peakB=std::max(peakB,std::abs(b[i]));}
    if(peakA<=0 || peakB<=0)return 1;
    const auto scale=[](float peak) {
        const float bounded=std::fmin(peak,1.f);
        const int exponent=int((std::bit_cast<std::uint32_t>(bounded)>>23)&255)-126;
        const unsigned shift=unsigned(std::clamp(-exponent,0,33));
        return std::bit_cast<float>(0x3e800000u+(shift<<23));
    };
    const float scaleA=scale(peakA),scaleB=scale(peakB);
    float aa=0,bb=0,ab=0;
    for(unsigned i=0;i<a.size();++i) {
        const float x=a[i]*scaleA,y=b[i]*scaleB;
        aa=std::fma(x,x,aa);bb=std::fma(y,y,bb);ab=std::fma(x,y,ab);
    }
    const float denominator=std::sqrt(aa*bb);
    if(std::abs(ab)<denominator)return ab/denominator;
    return ab<denominator?-1.f:1.f;
}
}
