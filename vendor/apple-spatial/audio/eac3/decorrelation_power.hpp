#pragma once
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
inline constexpr std::array<unsigned,23> DecorrelationBandSizes{
    6,6,6,6,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,3};
inline constexpr std::array<unsigned,23> DecorrelationBandOffsets{
    13,19,25,31,37,49,61,73,85,97,109,121,133,145,157,169,181,193,205,217,229,241,253};
inline constexpr std::array<unsigned,23> DecorrelationPowerGroups{
    0,0,0,0,1,1,1,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2};
struct DecorrelationPower {
    std::array<float,23> bands{};
    std::array<float,3> groups{-1,-1,-1};
    unsigned scaleShift=14;
};
// bed_decfrm 0x378640..0x37883C. Group energies intentionally retain the
// temporary scale and clamp to one; per-band energies restore the scale.
inline DecorrelationPower MeasureDecorrelationPower(std::span<const float> spectrum,
        unsigned first,unsigned end,unsigned firstBin) {
    if(first>end || first>=DecorrelationBandSizes.size() || end>DecorrelationBandSizes.size())
        throw std::invalid_argument("Invalid decorrelation band interval");
    unsigned count=0;for(unsigned band=first;band<end;++band)count+=DecorrelationBandSizes[band];
    if(firstBin>spectrum.size() || count>spectrum.size()-firstBin)
        throw std::invalid_argument("Truncated decorrelation spectrum");
    DecorrelationPower out;
    const unsigned lastGroup=end?DecorrelationPowerGroups[end-1]:DecorrelationPowerGroups[first];
    for(unsigned group=DecorrelationPowerGroups[first];group<=lastGroup;++group)out.groups[group]=0;
    if(first==end)return out;
    float peak=0;
    for(float sample:spectrum.subspan(firstBin,count))peak=std::max(peak,std::abs(sample));
    const unsigned exponent=(std::bit_cast<std::uint32_t>(peak)>>23)&255;
    out.scaleShift=unsigned(std::clamp(124-int(exponent),0,14));
    const float scale=std::bit_cast<float>(0x3f800000u+(out.scaleShift<<23));
    const float restore=std::bit_cast<float>(0x3f800000u-(out.scaleShift<<24));
    unsigned bin=firstBin;
    for(unsigned band=first;band<end;++band) {
        float sum=0;
        for(unsigned i=0;i<DecorrelationBandSizes[band];++i) {
            const float value=spectrum[bin++]*scale;sum=std::fma(value,value,sum);
        }
        out.bands[band]=sum*restore;
        auto& group=out.groups[DecorrelationPowerGroups[band]];
        group=std::fmin(std::max(sum+group,0.f),1.f);
    }
    return out;
}
}
