#pragma once
#include "coupling_strategy.hpp"

namespace MagicAapSpatial::Eac3 {
struct EnhancedCouplingChannel {
    bool newAmplitudes{},newAngles{},decorrelate{};
    std::array<unsigned,22> amplitudes{},angles{},chaos{};
};
struct CouplingMetadataState {
    CouplingStrategyState strategy{};
    bool phase{},enhancedExtension{};
    std::array<EnhancedCouplingChannel,5> enhanced{};
};
// The ordinary stereo phase flags alter the sign of channel one's coordinate.
// Original unpphsflgs 0x37C810 reads one flag per unmerged coupling band.
inline void UnpackCouplingPhase(BitReader& bits,CouplingMetadataState& state) {
    auto& s=state.strategy;auto& c=s.ordinary;
    if(!s.phaseFlags || (!c.channels[0].newCoordinates && !c.channels[1].newCoordinates))return;
    if(c.startBand>c.endBand || c.endBand>18)throw std::invalid_argument("Invalid coupling phase bands");
    for(unsigned b=c.startBand;b<c.endBand;++b) {
        if(!c.joined[b])state.phase=bits.Read(1)!=0;
        auto& m=c.channels[1].coordinates[b].mantissa;
        const int magnitude=m<0?-int(m):int(m);
        m=detail::SpxWrap16(state.phase?-magnitude:magnitude);
    }
}
// abkd_unpddpfixed 0x3A1E5C..0x3A275C, including original unpcplco and
// unpphsflgs calls. Enhanced angle/chaos syntax is retained for later DSP.
inline int UnpackCouplingMetadata(BitReader& bits,unsigned block,unsigned channels,
    CouplingMetadataState& state,const CouplingMetadataState& previous) {
    auto& s=state.strategy;auto& c=s.ordinary;
    if(block>=6 || !channels || channels>5)throw std::invalid_argument("Invalid coupling metadata configuration");
    if(!c.coupling)return 0;
    if(!s.enhanced) {
        for(unsigned ch=0;ch<channels;++ch) {
            auto& channel=c.channels[ch];
            if(!channel.participating){s.firstCoordinates[ch]=true;continue;}
            if(s.firstCoordinates[ch]){channel.newCoordinates=true;s.firstCoordinates[ch]=false;}
            else channel.newCoordinates=bits.Read(1)!=0;
            const int status=UnpackCouplingCoordinates(bits,block,ch,c,&previous.strategy.ordinary);
            if(status>0)return status;
        }
        UnpackCouplingPhase(bits,state);return 0;
    }
    if(s.enhancedBandCount>22 || s.enhancedStartBand>s.enhancedEndBand || s.enhancedEndBand>22)
        throw std::invalid_argument("Invalid enhanced coupling metadata bands");
    s.firstChannel=-1;state.enhancedExtension=bits.Read(1)!=0;
    int status=0;
    for(unsigned ch=0;ch<channels;++ch) {
        if(!c.channels[ch].participating){s.firstCoordinates[ch]=true;continue;}
        if(s.firstChannel<0)s.firstChannel=int(ch);
        auto& e=state.enhanced[ch];const bool following=int(ch)>s.firstChannel;
        if(s.firstCoordinates[ch]){e.newAmplitudes=true;e.newAngles=following;s.firstCoordinates[ch]=false;}
        else {e.newAmplitudes=bits.Read(1)!=0;e.newAngles=following && bits.Read(1)!=0;}
        if(e.newAmplitudes)for(unsigned b=0;b<s.enhancedBandCount;++b)e.amplitudes[b]=bits.Read(5);
        if(e.newAngles)for(unsigned b=0;b<s.enhancedBandCount;++b){e.angles[b]=bits.Read(6);e.chaos[b]=bits.Read(3);}
        if(!e.newAmplitudes || (!e.newAngles && following)) {
            const auto& old=previous.strategy;
            if(s.enhancedStartBand!=old.enhancedStartBand || s.enhancedEndBand!=old.enhancedEndBand)return 4112;
            for(unsigned b=s.enhancedStartBand;b<s.enhancedEndBand;++b)
                if(s.enhancedJoined[b]!=old.enhancedJoined[b])status=-4098;
        }
        if(following)e.decorrelate=bits.Read(1)!=0;
        else {
            for(unsigned b=0;b<s.enhancedBandCount;++b){e.angles[b]=0;e.chaos[b]=0;}
            e.decorrelate=false;
        }
    }
    return status;
}
}
