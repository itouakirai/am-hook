#pragma once
#include "decorrelation_power.hpp"

namespace MagicAapSpatial::Eac3 {
struct DecorrelationInterval {unsigned first=0,end=0;};
struct DecorrelationBinInterval {unsigned first=0,end=0;};
struct DecorrelationBlockGroup {unsigned first=0,count=0;};
struct DecorrelationBlockGroups {
    std::array<DecorrelationBlockGroup,6> groups{};
    unsigned count=0;
};
// BED 0x3778A0..0x377948 and 0x37AAE4. A new coupling strategy
// starts a group even when coupling is disabled by that strategy.
inline DecorrelationBlockGroups GroupDecorrelationBlocks(std::span<const bool> newStrategy) {
    if(newStrategy.empty() || newStrategy.size()>6)
        throw std::invalid_argument("Invalid decorrelation block count");
    DecorrelationBlockGroups result;
    result.count=1;result.groups[0]={0,1};
    for(unsigned block=1;block<newStrategy.size();++block) {
        if(newStrategy[block])result.groups[result.count++]={block,1};
        else ++result.groups[result.count-1].count;
    }
    return result;
}
// Global BED state +13724/+13728. Retain the union across channels and
// updates so old all-pass bands are advanced when the current interval shrinks.
inline void UpdateDecorrelationInterval(DecorrelationInterval& active,
        DecorrelationInterval current,bool syntaxActive) {
    const auto valid=[](DecorrelationInterval v){return v.first<=v.end && v.first<23 && v.end<=23;};
    if(!valid(active) || !valid(current))throw std::invalid_argument("Invalid decorrelation active bands");
    if(syntaxActive && active.first==active.end)active=current;
    else {active.first=std::min(active.first,current.first);active.end=std::max(active.end,current.end);}
}
inline DecorrelationBinInterval DecorrelationBins(DecorrelationInterval bands) {
    if(bands.first>bands.end || bands.first>=23 || bands.end>23)
        throw std::invalid_argument("Invalid decorrelation bin bands");
    unsigned count=0;
    for(unsigned band=bands.first;band<bands.end;++band)count+=DecorrelationBandSizes[band];
    const unsigned first=DecorrelationBandOffsets[bands.first];
    return {first,first+count};
}
}
