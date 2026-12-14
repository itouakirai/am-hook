#pragma once
#include "point_panner.hpp"
#include <algorithm>
#include <limits>

namespace MagicAapSpatial::ApplePanner {
inline constexpr float kMinimumSize=.000025f;
inline constexpr unsigned kSizeSteps=20;
inline constexpr float kSizeStep=.036842104f;
inline float NativeExp2(float value) {
    const float integral=std::floor(value),f=value-integral,square=f*f;
    return std::ldexp(((f*.6862793f+1.f)+square*.25482178f)+(f*square)*.058898926f,int(integral));
}
inline float NativeLog2(float value) {
    int exponent;const float f=std::frexp(value,&exponent);
    return ((f*4.0793457f+-2.6931152f)+(f*f)*-1.3862305f)+float(exponent);
}
inline float NativePow(float value,float exponent) {
    return value==0?0:NativeExp2(NativeLog2(value)*exponent);
}
inline float ScaleSize(float size) {
    if(!std::isfinite(size))throw std::invalid_argument("Nonfinite object size");
    if(size<=0)return 0;
    // Native full-size branch deliberately uses 1, not the last table value.
    if(size>=1)return 1;
    constexpr std::array<std::array<float,2>,5> table{{{0,0},{.2f,.075f},{.5f,.25f},{.75f,.45f},{1,.7f}}};
    for(unsigned i=1;i<table.size();++i)if(size<=table[i][0])
        return table[i-1][1]+((size-table[i-1][0])/(table[i][0]-table[i-1][0]))*(table[i][1]-table[i-1][1]);
    return 1;
}
inline float AdditionExponent(float size) {return size>.125f?size*-6.956522f+6.869565f:6.f;}
inline float AxisWeight(unsigned axis,float source,float position,float size) {
    if(size<kMinimumSize)return 0;
    const float distance=(source-position)*.25f;
    if(size<std::abs(distance))return 0;
    const float ratio=distance/size,square=ratio*ratio;
    float gain=NativeExp2(((square*square)*-.6328125f)*26.575424f);
    int exponent;std::frexp(gain,&exponent);
    if(exponent<-31 || exponent>1)return 0;
    if(axis==2)gain=std::cos((source*.34147748f)*4.f)*gain;
    return gain;
}
struct GridInterval {unsigned low,high;float fraction;};
inline GridInterval Interval(unsigned axis,float value) {
    if(!std::isfinite(value) || value<0)throw std::invalid_argument("Invalid size-grid coordinate");
    unsigned maximum=34;float step=.029411765f,scaled=value;
    if(axis==2){maximum=3;step=.33333334f;}
    if(axis==3){maximum=19;step=kSizeStep;scaled=(value*.71428573f)+(value*.71428573f);}
    if(scaled>=1.f)return {maximum,maximum,0};
    const unsigned low=unsigned(std::floor(scaled*float(maximum)));
    return {low,std::min(low+1,maximum),std::max((value-step*float(low))/step,0.f)};
}
// 0x5ee30c uses normalized min weights, not bilinear products.
inline std::array<float,4> GridWeights(float position,float size) {
    std::array<float,4> w{1.f-std::max(size,position),1.f-std::max(size,1.f-position),
                         1.f-std::max(1.f-size,position),1.f-std::max(1.f-size,1.f-position)};
    const float sum=((w[0]+w[1])+w[2])+w[3];
    for(auto& v:w)v/=sum;
    return w;
}
inline float InsideFade(Position p,unsigned dimensions,float size) {
    if(size<kMinimumSize)return 1;
    float nearest=std::min(p[0],1.f-p[0]);
    if(dimensions>=2)nearest=std::min({nearest,p[1],1.f-p[1]});
    if(dimensions==3)nearest=std::min(nearest,1.f-p[2]);
    if(size<nearest*.25f && nearest*.25f>.05f)return 1;
    return (nearest/(size*4.f))*((nearest*5.f)*(nearest*5.f));
}
inline void NormalizePseudo(std::span<float> gains) {
    float energy=0;for(float gain:gains)energy=energy+gain*gain;
    const float length=std::abs(energy)<std::numeric_limits<float>::min()?0:std::sqrt(energy);
    const float divisor=std::max(length,.00001f);
    for(auto& gain:gains){gain/=divisor;if(std::abs(gain)<std::numeric_limits<float>::min())gain=0;}
}
}
