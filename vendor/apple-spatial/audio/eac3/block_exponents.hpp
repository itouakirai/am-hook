#pragma once
#include "coupling_strategy.hpp"
#include "exponent_decoder.hpp"
#include "frame_exponent_strategies.hpp"

namespace MagicAapSpatial::Eac3 {
struct PackedExponents {
    std::span<const std::uint8_t> bytes{};
    std::size_t bitOffset{};
    unsigned factor{},groups{};
    bool coupling{};
};
struct ChannelExponentState {
    unsigned strategy{},bandwidthCode{},exponentEnd{},outputEnd{},gainRange{},effectiveGainRange{};
    PackedExponents packed{};
};
struct BlockExponentState {
    unsigned couplingStrategy{};
    PackedExponents couplingPacked{};
    std::array<ChannelExponentState,6> channels{};
};
struct FrameExponentConfig {
    unsigned block{},channels{};
    bool lfe{},explicitStrategies{};
    unsigned couplingStrategy{},couplingFrameStrategy{},lfeStrategy{};
    std::array<unsigned,5> channelStrategies{},channelFrameStrategies{};
};
// expd_saveptrs 0x39B7B8. Save a bounded view rather than native word pointers.
// The compressed frame backing these views must survive all blocks using it.
inline void SavePackedExponents(BitReader& bits,unsigned strategy,unsigned start,unsigned end,
    bool coupling,PackedExponents& packed) {
    if(strategy<1 || strategy>3 || start>end || end>256)
        throw std::invalid_argument("Invalid packed exponent configuration");
    const unsigned factor=1u<<(strategy-1),width=end-start,groupWidth=3*factor;
    unsigned groups=width/groupWidth;
    if(int(groups*groupWidth)<int(width)-1)++groups;
    packed={bits.Bytes(),bits.Position(),factor,groups,coupling};
    bits.Skip(4+7*groups);
}
inline ExponentStatus DecodePackedExponents(const PackedExponents& packed,std::span<std::int16_t> output) {
    return UnpackExponents(packed.bytes,packed.bitOffset,packed.factor,packed.groups,packed.coupling,output);
}
// checkexpstr 0x37D4CC: exponent reuse requires compatible prior coverage.
inline int CheckExponentStrategies(const FrameExponentConfig& config,const CouplingStrategyState& coupling,
    const CouplingStrategyState& previousCoupling,const BlockExponentState& state,const BlockExponentState& previous) {
    if(config.block>=6 || !config.channels || config.channels>5)
        throw std::invalid_argument("Invalid exponent strategy configuration");
    for(unsigned ch=0;ch<config.channels;++ch)
        if(!state.channels[ch].strategy && (!config.block || state.channels[ch].exponentEnd!=previous.channels[ch].exponentEnd))return 4101;
    if(config.lfe && !state.channels[config.channels].strategy && !config.block)return 4102;
    if(!coupling.ordinary.coupling || state.couplingStrategy)return 0;
    if(config.block && previousCoupling.ordinary.coupling) {
        if(coupling.enhanced) {
            if(previousCoupling.enhanced && coupling.enhancedStartBand==previousCoupling.enhancedStartBand &&
                coupling.enhancedEndBand==previousCoupling.enhancedEndBand)return 0;
        } else if(coupling.ordinary.startBand==previousCoupling.ordinary.startBand &&
            coupling.ordinary.endBand==previousCoupling.ordinary.endBand)return 0;
    }
    return 4100;
}
// abkd_unpddpfixed exponent strategy selection and channel bandwidth syntax.
inline int UnpackExponentStrategies(BitReader& bits,const FrameExponentConfig& config,
    const BlockPrefixState& spx,const CouplingStrategyState& coupling,BlockExponentState& state) {
    if(config.block>=6 || !config.channels || config.channels>5)
        throw std::invalid_argument("Invalid exponent strategy configuration");
    const auto select=[&](unsigned direct,unsigned frame) {
        if(config.explicitStrategies){if(direct>3)throw std::invalid_argument("Invalid exponent strategy");return direct;}
        if(frame>=FrameExponentStrategies.size())throw std::invalid_argument("Invalid frame exponent strategy");
        return FrameExponentStrategies[frame][config.block];
    };
    if(coupling.ordinary.coupling)state.couplingStrategy=select(config.couplingStrategy,config.couplingFrameStrategy);
    for(unsigned ch=0;ch<config.channels;++ch)state.channels[ch].strategy=select(config.channelStrategies[ch],config.channelFrameStrategies[ch]);
    if(config.lfe)state.channels[config.channels].strategy=config.lfeStrategy;
    for(unsigned ch=0;ch<config.channels;++ch) {
        auto& c=state.channels[ch];const bool coupled=coupling.ordinary.channels[ch].participating;
        if(coupled)c.exponentEnd=coupling.startBin;
        else if(spx.spx[ch].enabled)c.exponentEnd=25+12*spx.startBand;
        else {
            if(c.strategy){c.bandwidthCode=bits.Read(6);if(c.bandwidthCode>60)return 4103;}
            c.exponentEnd=3*c.bandwidthCode+73;
        }
        c.outputEnd=spx.spx[ch].enabled?25+12*spx.endBand:coupled?coupling.endBin:c.exponentEnd;
    }
    return 0;
}
// savepkexps 0x37C9DC: coupling first, FBW channels and gain ranges, then LFE.
inline void SaveBlockExponents(BitReader& bits,unsigned channels,bool lfe,bool rematrix,
    const CouplingStrategyState& coupling,BlockExponentState& state) {
    if(!channels || channels>5 || (rematrix && channels<2))throw std::invalid_argument("Invalid packed exponent channels");
    if(coupling.ordinary.coupling && state.couplingStrategy)
        SavePackedExponents(bits,state.couplingStrategy,coupling.startBin,coupling.endBin,true,state.couplingPacked);
    for(unsigned ch=0;ch<channels;++ch) {
        auto& c=state.channels[ch];
        if(c.strategy){SavePackedExponents(bits,c.strategy,0,c.exponentEnd,false,c.packed);c.gainRange=bits.Read(2);}
        c.effectiveGainRange=c.gainRange;
    }
    if(rematrix)state.channels[0].effectiveGainRange=state.channels[1].effectiveGainRange=
        std::min(state.channels[0].gainRange,state.channels[1].gainRange);
    if(lfe) {
        auto& c=state.channels[channels];
        if(c.strategy)SavePackedExponents(bits,c.strategy,0,c.outputEnd,false,c.packed);
    }
}
}
