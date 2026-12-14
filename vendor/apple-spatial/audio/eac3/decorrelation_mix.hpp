#pragma once
#include <algorithm>
#include <cmath>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
struct DecorrelationMix {
    float direct=1,allpass=0,attenuation=1;
};
// bed_decfrm 0x379590..0x3795EC. Keep polarity while the decorrelated
// contribution is zero; release it when that contribution becomes positive.
inline int UpdateDecorrelationPolarity(int previous,float correlation,float attenuation,float transient) noexcept {
    if(std::min(attenuation*attenuation,1.f-transient)>0)return 0;
    if(previous)return previous;
    return std::clamp(correlation,-1.f,1.f)>=-.2f?1:-1;
}
// bed_decfrm 0x3797BC..0x379840. latch is the band's signed polarity state;
// direction is the channel's polarity. Neither is a head-tracking direction.
inline DecorrelationMix MakeDecorrelationMix(float correlation,float attenuation,float transient,int latch,int direction) {
    const float corr=std::clamp(correlation,-1.f,1.f);
    const float power=std::min(attenuation*attenuation,1.f-transient);
    const float product=corr*power;
    const float positive=(1.f-power)+product;
    const float negative=(power-1.f)+product;
    float direct=corr<0?((corr+1.f)*power)-1.f:1.f-((1.f-corr)*power);
    if(latch!=0)direct=negative;
    if(latch==1)direct=positive;
    float allpass=0;
    if(direct==0)allpass=1;
    else if(direct!=1 && direct!=-1)allpass=std::sqrt(1.f-direct*direct);
    if(direction<0)allpass=-allpass;
    return {direct,allpass,attenuation};
}
inline void ApplyDecorrelationMix(std::span<float> direct,std::span<const float> allpass,const DecorrelationMix& mix) {
    if(direct.size()!=allpass.size())throw std::invalid_argument("Decorrelation mix dimensions mismatch");
    for(unsigned i=0;i<direct.size();++i) {
        const float original=mix.direct*direct[i];
        direct[i]=mix.attenuation==1?std::fma(mix.allpass,allpass[i],original):
            std::fma(mix.allpass*allpass[i],mix.attenuation,original);
    }
}
}
