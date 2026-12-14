#pragma once
#include "decorrelation_variance_tables.hpp"
#include <algorithm>
#include <array>
#include <cmath>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// The decorrelator's correlation/energy analysis uses a different band grid
// from its 23-band all-pass processing: DC..12, twenty 12-bin bands, 253..255.
inline constexpr std::array<unsigned,22> DecorrelationAnalysisSizes{
    13,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,12,3};
inline unsigned DecorrelationAnalysisOffset(unsigned band) {
    if(band>22)throw std::invalid_argument("Invalid decorrelation analysis band");
    return band==0?0:band==22?256:13+12*(band-1);
}
struct DecorrelationAnalysisRange {unsigned first=0,split=0,end=0;};
inline DecorrelationAnalysisRange DecorrelationAnalysisBands(unsigned first,unsigned end) {
    if(first>end || end>=DecorrelationBandMap.size())
        throw std::invalid_argument("Invalid decorrelation analysis interval");
    const unsigned split=unsigned(DecorrelationBandMap[first]);
    return {split<5?1:split-3,split,unsigned(DecorrelationBandMap[end])};
}
struct DecorrelationAnalysisEnergy {float below=0,above=0;};
// BED 0x376F48..0x37707C. Accumulate FMA within each band, then add
// the band powers with a separate rounding before averaging the bands.
inline DecorrelationAnalysisEnergy MeasureDecorrelationAnalysisEnergy(
    std::span<const float,256> spectrum,DecorrelationAnalysisRange bands) {
    if(bands.first>bands.split || bands.split>bands.end || bands.end>22)
        throw std::invalid_argument("Invalid decorrelation power bands");
    DecorrelationAnalysisEnergy result;
    unsigned bin=DecorrelationAnalysisOffset(bands.first);
    for(unsigned band=bands.first;band<bands.end;++band) {
        float power=0;
        for(unsigned i=0;i<DecorrelationAnalysisSizes[band];++i,++bin)
            power=std::fma(spectrum[bin],spectrum[bin],power);
        if(band<bands.split)result.below+=power;
        else result.above+=power;
    }
    result.below*=1.f/float(std::max(1u,bands.split-bands.first));
    result.above*=1.f/float(std::max(1u,bands.end-bands.split));
    return result;
}
}
