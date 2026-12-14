#pragma once
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
inline float SmoothDecorrelationValue(float current,float previous,bool wasActive) {
    return wasActive?std::fma(previous,0.8f,current*0.2f):current;
}
struct DecorrelationEnergyBias {float amount=0;bool forceUnity=false;};
// BED 0x37B0A8..0x37B18C. Inputs are nonnegative spectral powers.
// Preserve repeated subtraction: division followed by truncation changes
// the selected bin around exact multiples in binary32 arithmetic.
inline DecorrelationEnergyBias EstimateDecorrelationEnergyBias(float channel,float reference) {
    if(!std::isfinite(channel) || !std::isfinite(reference) || channel<0 || reference<0)
        throw std::invalid_argument("Invalid decorrelation power");
    if(channel>=reference)return {};
    if(channel<=reference*std::bit_cast<float>(0x3d430c31u))return {0,true};
    const float denominator=std::fmax(channel,std::bit_cast<float>(0x3089705fu));
    unsigned index=0;
    if(denominator<reference) {
        int count=-1;
        do {reference-=denominator;++count;}while(denominator<reference);
        if(count!=0)index=unsigned(std::min(count+1,20)-1);
    }
    constexpr std::array<std::uint32_t,20> table{
        1018643177u,1021302272u,1023980137u,1025963589u,1028386182u,
        1031345145u,1033379007u,1035586134u,1038281924u,1040880981u,
        1042891805u,1045347830u,1048347626u,1050293793u,1052531378u,
        1055264370u,1057783531u,1059822104u,1062312023u,1065353216u};
    return {std::bit_cast<float>(table[index]),false};
}
}
