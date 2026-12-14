#pragma once
#include "oam.hpp"

namespace MagicAapSpatial::AppleOam {
inline constexpr unsigned kDimensionalTrimLayouts=9;
inline constexpr int kDisabledTrimCode=16;
struct TrimConfiguration {
    bool automatic=true;
    std::array<int,5> codes{kDisabledTrimCode,kDisabledTrimCode,kDisabledTrimCode,0,0};
};
struct DimensionalTrim {
    unsigned mode=1,reserved=0,configurationMode=0;
    std::array<TrimConfiguration,kDimensionalTrimLayouts> layouts;
    std::vector<bool> bypass;
};
// AudioCodecs 0x5fd408, with defaults from 0x5ff3a8. These are wire
// codes, not dB values; renderer conversion must use the native tables.
inline DimensionalTrim ReadDimensionalTrim(PayloadBits& bits,unsigned signals) {
    DimensionalTrim out;out.bypass.resize(signals);
    out.mode=bits.Read(2);out.reserved=bits.Read(2);out.configurationMode=bits.Read(2);
    if(out.configurationMode==1)for(auto& layout:out.layouts)layout.automatic=false;
    if(out.configurationMode==2)for(auto& layout:out.layouts) {
        layout.automatic=bits.Read(1)!=0;
        if(layout.automatic)continue;
        if(bits.Read(1))continue;
        const unsigned flags=bits.Read(5);
        for(unsigned i=0;i<3;++i)if(flags&(1u<<i)) {
            const unsigned code=bits.Read(4);
            layout.codes[i]=(i && code<4)?kDisabledTrimCode:int(code);
        }
        for(unsigned i=3;i<5;++i)if(flags&(1u<<i)) {
            const bool positive=bits.Read(1)!=0;
            const int magnitude=int(bits.Read(4))+1;
            layout.codes[i]=positive?magnitude:-magnitude;
        }
    }
    if(bits.Read(1))for(unsigned i=0;i<signals;++i)out.bypass[i]=bits.Read(1)!=0;
    return out;
}
}
