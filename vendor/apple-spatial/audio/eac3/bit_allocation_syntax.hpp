#pragma once
#include "bit_reader.hpp"
#include "bit_allocator.hpp"
#include <array>

namespace MagicAapSpatial::Eac3 {
struct BitAllocationSyntaxConfig {
    unsigned block{},channels{},snrStrategy{},frameCoarseSnr{},frameFineSnr{};
    bool lfe{},coupling{},parameterSyntax{},fastGainSyntax{},conversionSnrSyntax{};
};
struct ChannelBitAllocationState {
    unsigned fastGain{},fineSnr{};
    bool dirty{};
};
struct BitAllocationSyntaxState {
    bool newParameters{},newSnr{};
    unsigned slowDecay{},fastDecay{},slowGain{},dbPerBit{},floor{},coarseSnr{},commonFineSnr{};
    bool newFastGain{},conversionSnrPresent{};
    unsigned conversionSnr{};
    bool firstLeak{},newLeak{};
    unsigned fastLeak{},slowLeak{};
    ChannelBitAllocationState coupling{};
    std::array<ChannelBitAllocationState,6> channels{};
};
// unpddpbai 0x37D870. All fields are syntax codes except the scaled leak values.
inline int UnpackBitAllocation(BitReader& bits,const BitAllocationSyntaxConfig& config,
    BitAllocationSyntaxState& s) {
    if(config.block>=6 || !config.channels || config.channels>5 || config.snrStrategy>3)
        throw std::invalid_argument("Invalid bit allocation syntax configuration");
    const unsigned total=config.channels+unsigned(config.lfe);
    if(!config.parameterSyntax) {
        s.newParameters=config.block==0;s.slowDecay=2;s.fastDecay=1;s.slowGain=1;s.dbPerBit=2;s.floor=7;
    } else {
        s.newParameters=bits.Read(1)!=0;
        if(!config.block && !s.newParameters)return 4104;
        if(s.newParameters){s.slowDecay=bits.Read(2);s.fastDecay=bits.Read(2);s.slowGain=bits.Read(2);s.dbPerBit=bits.Read(2);s.floor=bits.Read(3);}
    }
    if(config.snrStrategy==0) {
        s.coarseSnr=config.frameCoarseSnr;
        if(config.coupling)s.coupling.fineSnr=config.frameFineSnr;
        for(unsigned ch=0;ch<total;++ch)s.channels[ch].fineSnr=config.frameFineSnr;
    } else if(config.snrStrategy<=2) {
        s.newSnr=config.block==0 || bits.Read(1)!=0;
        if(s.newSnr) {
            s.coarseSnr=bits.Read(6);
            if(config.snrStrategy==1) {
                s.commonFineSnr=bits.Read(4);s.coupling.fineSnr=s.commonFineSnr;
                // Native also writes the extra channel slot without LFE.
                for(unsigned ch=0;ch<=config.channels;++ch)s.channels[ch].fineSnr=s.commonFineSnr;
            } else {
                if(config.coupling)s.coupling.fineSnr=bits.Read(4);
                for(unsigned ch=0;ch<total;++ch)s.channels[ch].fineSnr=bits.Read(4);
            }
        }
    }
    if(config.fastGainSyntax) {
        s.newFastGain=bits.Read(1)!=0;
        if(config.coupling)s.coupling.fastGain=s.newFastGain?bits.Read(3):4;
        for(unsigned ch=0;ch<total;++ch)s.channels[ch].fastGain=s.newFastGain?bits.Read(3):4;
    }
    if(config.conversionSnrSyntax) {
        s.conversionSnrPresent=bits.Read(1)!=0;
        if(s.conversionSnrPresent)s.conversionSnr=bits.Read(10);
    }
    if(config.coupling) {
        if(s.firstLeak){s.newLeak=true;s.firstLeak=false;}else s.newLeak=bits.Read(1)!=0;
        if(s.newLeak){s.fastLeak=768+256*bits.Read(3);s.slowLeak=768+256*bits.Read(3);s.coupling.dirty=true;}
    }
    if(s.newParameters || (config.snrStrategy!=0 && s.newSnr) || (config.fastGainSyntax && s.newFastGain)) {
        for(unsigned ch=0;ch<total;++ch)s.channels[ch].dirty=true;
        s.coupling.dirty=true;
    }
    return 0;
}
}
