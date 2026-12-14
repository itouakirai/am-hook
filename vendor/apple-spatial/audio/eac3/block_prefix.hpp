#pragma once
#include "bit_reader.hpp"
#include "spectral_extension.hpp"

namespace MagicAapSpatial::Eac3 {
struct BlockPrefixConfig {
    unsigned block{},audioCodingMode{},channels{},programs{};
    bool blockSwitchSyntax{},ditherSyntax{};
};
struct BlockPrefixState {
    std::array<bool,5> shortBlocks{},dither{},firstSpxCoordinates{};
    std::array<bool,2> dynamicRangePresent{};
    std::array<std::int16_t,2> dynamicRange{};
    bool newSpxStrategy{},spxEnabled{},newSpxBandStructure{};
    unsigned sourceBand{},startCode{},endCode{},startBand{},endBand{},bandCount{};
    std::array<bool,17> joined{};
    std::array<unsigned,15> bandSizes{};
    std::array<unsigned,5> coordinateMaster{};
    std::array<SpectralExtensionConfig,5> spx{};
};
// abkd_unpddpfixed 0x3A1178 through 0x3A19F4: block flags, dynamic range,
// SPX strategy and coordinates. The next syntax field is coupling strategy.
// The caller supplies frame-initialized state and the preceding block layout.
inline int UnpackBlockPrefix(BitReader& bits,const BlockPrefixConfig& config,
    BlockPrefixState& state,const BlockPrefixState& previous) {
    if(config.block>=6 || config.channels>5 || !config.channels || config.programs>2 ||
        !config.programs || config.audioCodingMode>7)
        throw std::invalid_argument("Invalid E-AC-3 block prefix configuration");
    if(config.blockSwitchSyntax)for(unsigned ch=0;ch<config.channels;++ch)state.shortBlocks[ch]=bits.Read(1)!=0;
    if(config.ditherSyntax)for(unsigned ch=0;ch<config.channels;++ch)state.dither[ch]=bits.Read(1)!=0;
    for(unsigned p=0;p<config.programs;++p) {
        state.dynamicRangePresent[p]=bits.Read(1)!=0;
        if(state.dynamicRangePresent[p]) {
            const int value=int(bits.Read(8));
            state.dynamicRange[p]=std::int16_t((value>=128?value-256:value)*128);
        }
    }
    state.newSpxStrategy=config.block==0 || bits.Read(1)!=0;
    if(state.newSpxStrategy) {
        state.spxEnabled=bits.Read(1)!=0;
        if(state.spxEnabled) {
            if(config.audioCodingMode==1)state.spx[0].enabled=true;
            else for(unsigned ch=0;ch<config.channels;++ch)state.spx[ch].enabled=bits.Read(1)!=0;
            constexpr std::array<unsigned,8> beginMap{2,3,4,5,6,7,9,11},endMap{5,6,7,9,11,13,15,17};
            state.sourceBand=bits.Read(2);
            state.startCode=bits.Read(3);state.startBand=beginMap[state.startCode];
            state.endCode=bits.Read(3);state.endBand=endMap[state.endCode];
            if(state.sourceBand>=state.startBand || state.startBand>=state.endBand)return 6401;
            state.newSpxBandStructure=bits.Read(1)!=0;
            if(state.newSpxBandStructure)
                for(unsigned b=state.startBand+1;b<state.endBand;++b)state.joined[b]=bits.Read(1)!=0;
            state.bandCount=1;state.bandSizes[0]=1;
            for(unsigned b=state.startBand+1;b<state.endBand;++b) {
                if(state.joined[b])++state.bandSizes[state.bandCount-1];
                else state.bandSizes[state.bandCount++]=1;
            }
        } else for(unsigned ch=0;ch<config.channels;++ch) {
            state.spx[ch].enabled=false;state.firstSpxCoordinates[ch]=true;
        }
    }
    if(!state.spxEnabled)return 0;
    if(state.startBand>=state.endBand || state.endBand>17 || state.bandCount>15)
        throw std::invalid_argument("Invalid retained SPX strategy");
    for(unsigned ch=0;ch<config.channels;++ch) {
        auto& spx=state.spx[ch];
        if(!spx.enabled){state.firstSpxCoordinates[ch]=true;continue;}
        if(state.firstSpxCoordinates[ch]){spx.newCoordinates=true;state.firstSpxCoordinates[ch]=false;}
        else spx.newCoordinates=bits.Read(1)!=0;
        if(spx.newCoordinates) {
            spx.blend=std::int16_t(bits.Read(5)*1024);
            state.coordinateMaster[ch]=3*bits.Read(2);
            for(unsigned b=0;b<state.bandCount;++b) {
                const unsigned exponent=bits.Read(4),mantissa=bits.Read(2);
                spx.coordinates[b]={std::int16_t(state.coordinateMaster[ch]+exponent),
                    std::int16_t(exponent==15?mantissa*8192:16384+mantissa*4096)};
            }
        } else {
            if(state.startBand!=previous.startBand || state.endBand!=previous.endBand)return 4111;
            for(unsigned b=state.startBand;b<state.endBand;++b)
                if(state.joined[b]!=previous.joined[b])return 4111;
        }
        spx.sourceBand=state.sourceBand;spx.startBand=state.startBand;spx.endBand=state.endBand;
        spx.endCode=state.endCode;spx.bandCount=state.bandCount;spx.bandSizes=state.bandSizes;
    }
    return 0;
}
}
