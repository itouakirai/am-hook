#pragma once
#include "bit_allocation_syntax.hpp"

namespace MagicAapSpatial::Eac3 {
struct ChannelDeltaAllocation {
    unsigned strategy{},count{};
    std::array<BitAllocationDelta,8> segments{};
};
struct DeltaAllocationState {
    bool present{};
    ChannelDeltaAllocation coupling{};
    std::array<ChannelDeltaAllocation,5> channels{};
};
// unpdeltbai 0x37CC88. Mode 0 reuses, mode 1 supplies segments, 2/3 clear.
inline int UnpackDeltaAllocation(BitReader& bits,unsigned block,unsigned channels,bool coupling,
    DeltaAllocationState& state,BitAllocationSyntaxState& allocation) {
    if(block>=6 || !channels || channels>5)throw std::invalid_argument("Invalid delta allocation configuration");
    state.present=bits.Read(1)!=0;
    if(!state.present) {
        if(!block){state.coupling.count=0;for(unsigned ch=0;ch<channels;++ch)state.channels[ch].count=0;}
        return 0;
    }
    if(coupling)state.coupling.strategy=bits.Read(2);
    for(unsigned ch=0;ch<channels;++ch)state.channels[ch].strategy=bits.Read(2);
    const auto unpack=[&](ChannelDeltaAllocation& c,ChannelBitAllocationState& a) {
        if(c.strategy==1) {
            c.count=bits.Read(3)+1;
            for(unsigned i=0;i<c.count;++i) {
                auto& d=c.segments[i];d.offset=std::int16_t(bits.Read(5));d.length=std::int16_t(bits.Read(4));d.code=std::int16_t(bits.Read(3));
            }
            a.dirty=true;
        } else if(c.strategy>=2){c.count=0;a.dirty=true;}
        else if(!block)return 4107;
        return 0;
    };
    if(coupling){const int status=unpack(state.coupling,allocation.coupling);if(status)return status;}
    for(unsigned ch=0;ch<channels;++ch){const int status=unpack(state.channels[ch],allocation.channels[ch]);if(status)return status;}
    return 0;
}
// abk_calcminsnrflg 0x37BC24 tests all active fine offsets and the coarse offset.
inline bool MinimumSnr(unsigned channels,bool lfe,bool coupling,const BitAllocationSyntaxState& s) {
    if(!channels || channels>5)throw std::invalid_argument("Invalid minimum-SNR channels");
    unsigned combined=s.coarseSnr;
    if(coupling)combined|=s.coupling.fineSnr;
    for(unsigned ch=0;ch<channels+unsigned(lfe);++ch)combined|=s.channels[ch].fineSnr;
    return combined==0;
}
}
