#pragma once
#include "block_prefix.hpp"

namespace MagicAapSpatial::Eac3 {
struct CouplingStrategyState {
    CouplingCoordinateState ordinary{};
    bool newStrategy{},enhanced{},phaseFlags{},newBandStructure{},newEnhancedBandStructure{};
    unsigned startBin{},endBin{},startCode{},endCode{},allocationStartBand{};
    int firstChannel{};
    std::array<bool,5> firstCoordinates{};
    bool firstLeak{};
    unsigned enhancedStartCode{},enhancedEndCode{},enhancedStartBand{},enhancedEndBand{},enhancedBandCount{};
    std::array<bool,22> enhancedJoined{};
    std::array<unsigned,23> enhancedBoundaries{};
};
// abkd_unpddpfixed's coupling-strategy section, 0x3A19F4 to 0x3A1E5C.
// Frame syntax supplies the new-strategy/in-use flags for each block.
inline int UnpackCouplingStrategy(BitReader& bits,unsigned audioCodingMode,unsigned channels,
    bool newStrategy,bool inUse,const BlockPrefixState& spx,CouplingStrategyState& s) {
    if(audioCodingMode>7 || !channels || channels>5)
        throw std::invalid_argument("Invalid coupling strategy channel configuration");
    s.newStrategy=newStrategy;s.ordinary.coupling=inUse;
    if(!newStrategy)return 0;
    if(!inUse) {
        for(unsigned ch=0;ch<channels;++ch){s.ordinary.channels[ch].participating=false;s.firstCoordinates[ch]=true;}
        s.firstLeak=true;s.phaseFlags=false;s.firstChannel=0;return 0;
    }
    s.enhanced=bits.Read(1)!=0;
    if(!audioCodingMode)return 4098;
    if(audioCodingMode<3){s.ordinary.channels[0].participating=true;s.ordinary.channels[1].participating=true;}
    else {
        unsigned count=0;
        for(unsigned ch=0;ch<channels;++ch){s.ordinary.channels[ch].participating=bits.Read(1)!=0;count+=s.ordinary.channels[ch].participating;}
        if(count<2)return 4110;
    }
    for(unsigned ch=0;ch<channels;++ch)if(s.ordinary.channels[ch].participating){s.firstChannel=int(ch);break;}
    if(!s.enhanced) {
        constexpr std::array<unsigned,16> allocationBand{31,35,37,39,41,42,43,44,45,45,46,46,47,47,48,48};
        s.phaseFlags=audioCodingMode==2 && bits.Read(1)!=0;
        s.startCode=bits.Read(4);s.ordinary.startBand=s.startCode;
        if(spx.spxEnabled) {
            if(!spx.startBand)throw std::invalid_argument("Invalid SPX start for coupling");
            s.ordinary.endBand=spx.startBand-1;
        } else {s.endCode=bits.Read(4);s.ordinary.endBand=s.endCode+3;}
        if(s.ordinary.startBand>s.ordinary.endBand)return 4109;
        s.startBin=12*s.ordinary.startBand+37;s.endBin=12*s.ordinary.endBand+37;
        s.allocationStartBand=allocationBand[s.startCode];
        s.newBandStructure=bits.Read(1)!=0;s.ordinary.joined[s.ordinary.startBand]=0;
        if(s.newBandStructure)for(unsigned b=s.ordinary.startBand+1;b<s.ordinary.endBand;++b)s.ordinary.joined[b]=std::int16_t(bits.Read(1));
        return 0;
    }
    constexpr std::array<unsigned,16> startMap{0,2,4,5,6,7,8,9,10,11,12,13,14,16,18,20};
    constexpr std::array<unsigned,23> binMap{13,19,25,31,37,49,61,73,85,97,109,121,133,145,157,169,181,193,205,217,229,241,253};
    constexpr std::array<unsigned,16> allocationBand{13,25,31,35,37,39,41,42,43,44,45,45,46,47,48,49};
    s.enhancedStartCode=bits.Read(4);s.enhancedStartBand=startMap[s.enhancedStartCode];
    if(spx.spxEnabled)s.enhancedEndBand=spx.startCode>5?2*spx.startCode:spx.startCode+5;
    else {s.enhancedEndCode=bits.Read(4);s.enhancedEndBand=s.enhancedEndCode+7;}
    s.newEnhancedBandStructure=bits.Read(1)!=0;s.enhancedJoined[s.enhancedStartBand]=false;
    if(s.enhancedEndBand>22)throw std::invalid_argument("Invalid enhanced coupling end band");
    if(s.newEnhancedBandStructure)
        for(unsigned b=std::max(s.enhancedStartBand,8u)+1;b<s.enhancedEndBand;++b)s.enhancedJoined[b]=bits.Read(1)!=0;
    s.startBin=binMap[s.enhancedStartBand];s.endBin=binMap[s.enhancedEndBand];
    if(s.startBin>s.endBin)return 4109;
    s.allocationStartBand=allocationBand[s.enhancedStartCode];s.enhancedBandCount=0;
    for(unsigned b=s.enhancedStartBand;b<s.enhancedEndBand;++b)
        if(!s.enhancedJoined[b])s.enhancedBoundaries[s.enhancedBandCount++]=binMap[b];
    s.enhancedBoundaries[s.enhancedBandCount]=binMap[s.enhancedEndBand];
    return 0;
}
}
