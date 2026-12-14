#pragma once
#include "block_syntax.hpp"
#include <bit>

namespace MagicAapSpatial::Eac3 {
struct FrameSyntaxConfig {
    unsigned blocks{},channels{},audioCodingMode{},streamType{},frameWords{};
    bool lfe{};
};
struct FrameSyntaxState {
    bool explicitExponents{},ahtSyntax{},transientSyntax{},blockSwitchSyntax{},ditherSyntax{};
    unsigned snrStrategy{};
    bool allocationSyntax{},fastGainSyntax{},deltaSyntax{},skipSyntax{},spxAttenuationSyntax{};
    std::size_t skipFlagPosition{};
    std::array<bool,6> newCoupling{},couplingInUse{};
    std::array<unsigned,6> couplingExponents{},lfeExponents{};
    std::array<std::array<unsigned,5>,6> channelExponents{};
    unsigned couplingFrameExponent{};
    std::array<unsigned,5> channelFrameExponents{},converterExponents{};
    bool converterExponentsPresent{},couplingAht{};
    std::array<bool,6> channelAht{};
    unsigned coarseSnr{},fineSnr{};
    std::array<bool,5> transient{},notch{};
    std::array<unsigned,5> transientLocation{},transientLength{},notchCode{};
    bool blockStartsPresent{};
};
// FED_run 0x396DCC, E-AC-3 audio-frame syntax preceding abkd_blkinit.
// The independent BSI parser must position the reader and supply this config.
inline void UnpackFrameSyntax(BitReader& bits,const FrameSyntaxConfig& c,FrameSyntaxState& s) {
    if((c.blocks!=1 && c.blocks!=2 && c.blocks!=3 && c.blocks!=6) || !c.channels || c.channels>5 ||
        c.audioCodingMode>7 || c.streamType>2 || !c.frameWords || c.frameWords>2048)
        throw std::invalid_argument("Invalid audio-frame syntax configuration");
    s={};
    s.explicitExponents=c.blocks==6?bits.Read(1)!=0:true;
    s.ahtSyntax=c.blocks==6 && bits.Read(1)!=0;
    s.snrStrategy=bits.Read(2);s.transientSyntax=bits.Read(1)!=0;
    s.blockSwitchSyntax=bits.Read(1)!=0;s.ditherSyntax=bits.Read(1)!=0;
    s.allocationSyntax=bits.Read(1)!=0;s.fastGainSyntax=bits.Read(1)!=0;s.deltaSyntax=bits.Read(1)!=0;
    s.skipFlagPosition=bits.Position();s.skipSyntax=bits.Read(1)!=0;s.spxAttenuationSyntax=bits.Read(1)!=0;
    if(c.audioCodingMode>1)for(unsigned b=0;b<c.blocks;++b) {
        s.newCoupling[b]=!b || bits.Read(1)!=0;
        s.couplingInUse[b]=s.newCoupling[b]?bits.Read(1)!=0:s.couplingInUse[b-1];
    }
    if(s.explicitExponents)for(unsigned b=0;b<c.blocks;++b) {
        if(s.couplingInUse[b])s.couplingExponents[b]=bits.Read(2);
        for(unsigned ch=0;ch<c.channels;++ch)s.channelExponents[b][ch]=bits.Read(2);
    } else {
        if(std::any_of(s.couplingInUse.begin(),s.couplingInUse.end(),[](bool v){return v;}))
            s.couplingFrameExponent=bits.Read(5);
        for(unsigned ch=0;ch<c.channels;++ch)s.channelFrameExponents[ch]=bits.Read(5);
        for(unsigned b=0;b<c.blocks;++b) {
            if(s.couplingInUse[b])s.couplingExponents[b]=FrameExponentStrategies[s.couplingFrameExponent][b];
            for(unsigned ch=0;ch<c.channels;++ch)s.channelExponents[b][ch]=FrameExponentStrategies[s.channelFrameExponents[ch]][b];
        }
    }
    if(c.lfe)for(unsigned b=0;b<c.blocks;++b)s.lfeExponents[b]=bits.Read(1);
    if(!c.streamType) {
        s.converterExponentsPresent=c.blocks==6 || bits.Read(1)!=0;
        if(s.converterExponentsPresent)for(unsigned ch=0;ch<c.channels;++ch)s.converterExponents[ch]=bits.Read(5);
    }
    if(s.ahtSyntax) {
        unsigned couplingChanges=0,lfeChanges=0;std::array<unsigned,5> changes{};
        for(unsigned b=0;b<c.blocks;++b) {
            couplingChanges+=s.newCoupling[b] || s.couplingExponents[b] || !s.couplingInUse[b];
            for(unsigned ch=0;ch<c.channels;++ch)changes[ch]+=s.channelExponents[b][ch]!=0;
            lfeChanges+=!c.lfe || s.lfeExponents[b]!=0;
        }
        s.couplingAht=couplingChanges==1 && bits.Read(1)!=0;
        for(unsigned ch=0;ch<c.channels;++ch)s.channelAht[ch]=changes[ch]==1 && bits.Read(1)!=0;
        if(lfeChanges==1)s.channelAht[c.channels]=bits.Read(1)!=0;
    }
    if(!s.snrStrategy){s.coarseSnr=bits.Read(6);s.fineSnr=bits.Read(4);}
    if(s.transientSyntax)for(unsigned ch=0;ch<c.channels;++ch) {
        s.transient[ch]=bits.Read(1)!=0;
        if(s.transient[ch]){s.transientLocation[ch]=bits.Read(10);s.transientLength[ch]=bits.Read(8);}
    }
    if(s.spxAttenuationSyntax)for(unsigned ch=0;ch<c.channels;++ch) {
        s.notch[ch]=bits.Read(1)!=0;if(s.notch[ch])s.notchCode[ch]=bits.Read(5);
    }
    if(c.blocks!=1) {
        s.blockStartsPresent=bits.Read(1)!=0;
        if(s.blockStartsPresent)bits.Skip((c.blocks-1)*(4+std::bit_width(c.frameWords-1)));
    }
}
inline BlockSyntaxConfig MakeBlockSyntaxConfig(const FrameSyntaxConfig& c,const FrameSyntaxState& s,unsigned block) {
    if(block>=c.blocks)throw std::invalid_argument("Invalid block index");
    return {block,c.audioCodingMode,c.channels,c.audioCodingMode?1u:2u,16,c.lfe,s.blockSwitchSyntax,s.ditherSyntax,
        s.newCoupling[block],s.couplingInUse[block],s.explicitExponents,s.couplingExponents[block],
        s.couplingFrameExponent,s.lfeExponents[block],s.channelExponents[block],s.channelFrameExponents,
        s.snrStrategy,s.coarseSnr,s.fineSnr,s.allocationSyntax,s.fastGainSyntax,!c.streamType,s.deltaSyntax,s.skipSyntax};
}
}
