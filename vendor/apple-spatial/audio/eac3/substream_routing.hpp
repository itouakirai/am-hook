#pragma once
#include "output_mixer.hpp"
#include <cstdint>

namespace MagicAapSpatial::Eac3 {
struct ChannelConfiguration {int independentMode;std::uint16_t dependentMap;int replacementSlot;};
// ddp_udc_int_valid_chan_configs, AudioCodecs 0x85A628. The first eight
// configurations are ordinary acmod values; the rest add dependent channels.
inline constexpr std::array<ChannelConfiguration,29> ChannelConfigurations{{
    {0,0,-1},{1,0,-1},{2,0,-1},{3,0,-1},{4,0,-1},{5,0,-1},{6,0,-1},{7,0,-1},
    {3,0x4008,7},{6,0x1880,7},{7,0x1880,7},{7,0x4008,7},{3,0xe400,-1},
    {6,0xa020,1},{6,0xa010,1},{6,0x1840,1},{6,0x1a00,1},{7,0xe400,-1},
    {7,0xa020,-1},{7,0xa010,-1},{7,0x1840,-1},{7,0x1a00,-1},{7,0x5888,-1},
    {6,0x1900,7},{7,0x1900,7},{6,0x1980,1},{7,0x5908,-1},{7,0x1980,-1},{7,0x1804,-1}}};
inline constexpr std::array<int,8> BitstreamSlotToOutput{0,2,1,4,5,3,6,7};
inline constexpr std::uint16_t PairedChannelMapBits=0x0674;
inline constexpr std::uint16_t ExtendedChannelMapBits=0x07fe;
inline constexpr std::uint16_t ExtendedFullRangeMapBits=0x07fc;
inline unsigned ChannelMapCount(std::uint16_t map) noexcept {
    unsigned count=0;
    for(unsigned bit=1;bit<=0x8000;bit<<=1)if(map&bit)count+=(bit&PairedChannelMapBits)?2:1;
    return count;
}
struct SubstreamRouting {
    // BED slot (L,C,R,Ls,Rs,LFE) -> shared PCM output plane. -1 is unbound.
    std::array<int,6> independent{0,2,1,4,5,3};
    std::array<int,6> dependent{-1,-1,-1,-1,-1,-1};
    int extendedChannels=0,replacementSlot=-1,dependentDisposition=0;
};
// Pointer-free counterpart of mapdecbufs 0x38FCF0. The same mapping applies
// to PCM views and overlap/history views. A rejected dependent configuration
// leaves the independent routes intact, as the original does.
inline SubstreamRouting MapSubstreamChannels(bool splitSurround,int outputConfiguration,bool outputLfe,
    bool dependentEligible,unsigned independentMode,bool independentLfe,
    unsigned dependentMode,bool dependentLfe,std::uint16_t dependentMap) {
    if(independentMode>7 || dependentMode>7 || outputConfiguration < -1 || outputConfiguration>=29)
        throw std::invalid_argument("E-AC-3 substream routing configuration");
    SubstreamRouting result;
    if(!dependentEligible || (outputConfiguration>=0 && outputConfiguration<8))return result;
    const auto reject=[&] {result.extendedChannels=0;result.dependentDisposition=0;return result;};
    const unsigned extended=ChannelMapCount(dependentMap&ExtendedFullRangeMapBits);
    result.extendedChannels=int(extended);
    constexpr std::array<unsigned,8> channels{2,1,2,3,3,4,4,5};
    if(extended>3 || ChannelMapCount(dependentMap)!=channels[dependentMode]+unsigned(dependentLfe) ||
       (dependentMap&3)==2 || (!independentLfe && (dependentMap&1)))return reject();
    if((dependentMap&0xfffe)==2)result.replacementSlot=6;
    else if(dependentMap&ExtendedChannelMapBits) {
        bool found=false;
        for(unsigned i=8;i<ChannelConfigurations.size();++i) {
            const auto& config=ChannelConfigurations[i];
            if(config.independentMode==int(independentMode) && config.dependentMap==(dependentMap&0xfffc)) {
                if(dependentMap&2)result.replacementSlot=config.replacementSlot;
                found=true;break;
            }
        }
        if(!found || ((dependentMap&2) && result.replacementSlot==-1))return reject();
    }
    if(outputConfiguration==-1)result.dependentDisposition=2;
    else {
        const auto selected=ChannelConfigurations[outputConfiguration].dependentMap;
        const unsigned common=ChannelMapCount(dependentMap&selected&ExtendedFullRangeMapBits)+
            unsigned((dependentMap&0x8) && (selected&0x10))+
            unsigned((dependentMap&0x100) && (selected&0x200))+
            unsigned((dependentMap&0x80) && (selected&0x4));
        if(common==2 || (common==1 && extended==1))result.dependentDisposition=2;
        else if(common==1 && extended==2)result.dependentDisposition=1;
        else return reject();
    }
    unsigned channel=0,extra=0;
    const auto bind=[&](unsigned ordinal,int output) {
        if(ordinal>=6 || output<0 || output>=8)throw std::invalid_argument("E-AC-3 dependent channel extent");
        const int slot=OutputChannelMap[dependentMode][ordinal];
        if(slot<0)throw std::invalid_argument("E-AC-3 dependent channel slot");
        result.dependent[slot]=output;
    };
    for(unsigned bitIndex=0;bitIndex<14;++bitIndex) {
        const unsigned bit=0x8000u>>bitIndex;
        if(!(dependentMap&bit))continue;
        if(bit&0xf801) {
            result.independent[bitIndex]=-1;
            bind(channel++,BitstreamSlotToOutput[bitIndex]);
        } else {
            bind(channel++,int(6+extra++));
            if(bit&PairedChannelMapBits)bind(channel++,int(6+extra++));
        }
    }
    const bool preserveLayout=!splitSurround && outputConfiguration==-1;
    if(preserveLayout && (dependentMap&2)) {
        bind(channel++,BitstreamSlotToOutput[result.replacementSlot]);
        if(result.replacementSlot<=5)result.independent[result.replacementSlot]=-1;
        else ++result.extendedChannels;
    } else {
        result.replacementSlot=-1;
        if(splitSurround && (dependentMap&0xfffc)==0x1900) {
            const int slot=dependentMode==7?3:dependentMode==6?1:
                OutputChannelMap[dependentMode][channels[dependentMode]-1]+1;
            if(slot<0 || slot>=6 || extra+6>=8)throw std::invalid_argument("E-AC-3 split surround extent");
            result.dependent[slot]=int(extra+6);++result.extendedChannels;
        }
    }
    if(outputLfe && (dependentMap&1) && (!(dependentMap&2) || preserveLayout)) {
        result.independent[5]=-1;
        if(dependentLfe)result.dependent[5]=3;
        else bind(channel,3);
    }
    return result;
}
}
