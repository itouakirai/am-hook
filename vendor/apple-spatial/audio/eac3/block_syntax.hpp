#pragma once
#include "block_exponents.hpp"
#include "coupling_metadata.hpp"
#include "delta_allocation_syntax.hpp"
#include "stereo_rematrix.hpp"

namespace MagicAapSpatial::Eac3 {
struct BlockSyntaxConfig {
    unsigned block{},audioCodingMode{},channels{},programs{},bitstreamId{16};
    bool lfe{},blockSwitchSyntax{},ditherSyntax{},newCouplingStrategy{},couplingInUse{};
    bool explicitExponentStrategies{};
    unsigned couplingExponentStrategy{},couplingFrameExponentStrategy{},lfeExponentStrategy{};
    std::array<unsigned,5> channelExponentStrategies{},channelFrameExponentStrategies{};
    unsigned snrStrategy{},frameCoarseSnr{},frameFineSnr{};
    bool allocationParameterSyntax{},fastGainSyntax{},conversionSnrSyntax{},deltaSyntax{},skipSyntax{};
};
struct BlockSkipData {
    bool present{};
    unsigned byteCount{};
    std::size_t syntaxStart{},syntaxEnd{},payloadOffset{};
    std::span<const std::uint8_t> frame{};
};
struct BlockSyntaxState {
    BlockPrefixState prefix{};
    CouplingMetadataState coupling{};
    RematrixState rematrix{};
    BlockExponentState exponents{};
    BitAllocationSyntaxState allocation{};
    DeltaAllocationState delta{};
    bool minimumSnr{};
    BlockSkipData skip{};
};
// Complete abkd_unpddpfixed 0x3A1178 syntax order. Frame header/setup supplies
// the config and initialized retained state; this does not parse a syncframe.
// Positive native statuses are fatal; negative layout warnings survive unless
// a later stage reports an error. Caller handles rollback/recovery policy.
inline int UnpackBlockSyntax(BitReader& bits,const BlockSyntaxConfig& config,
    BlockSyntaxState& state,const BlockSyntaxState& previous) {
    int status=UnpackBlockPrefix(bits,{config.block,config.audioCodingMode,config.channels,config.programs,
        config.blockSwitchSyntax,config.ditherSyntax},state.prefix,previous.prefix);
    if(status)return status;
    auto& coupling=state.coupling.strategy;
    status=UnpackCouplingStrategy(bits,config.audioCodingMode,config.channels,config.newCouplingStrategy,
        config.couplingInUse,state.prefix,coupling);
    if(status)return status;
    status=UnpackCouplingMetadata(bits,config.block,config.channels,state.coupling,previous.coupling);
    if(status>0)return status;
    int warning=status;
    status=UnpackRematrixStrategy(bits,int(config.block),int(config.bitstreamId),int(config.audioCodingMode),
        coupling.ordinary.coupling,int(coupling.startBin),state.prefix.spxEnabled,int(state.prefix.startBand),
        previous.rematrix.count,state.rematrix);
    if(status>0)return status;
    if(status)warning=status;
    FrameExponentConfig exponentConfig{config.block,config.channels,config.lfe,config.explicitExponentStrategies,
        config.couplingExponentStrategy,config.couplingFrameExponentStrategy,config.lfeExponentStrategy,
        config.channelExponentStrategies,config.channelFrameExponentStrategies};
    status=UnpackExponentStrategies(bits,exponentConfig,state.prefix,coupling,state.exponents);
    if(status)return status;
    status=CheckExponentStrategies(exponentConfig,coupling,previous.coupling.strategy,state.exponents,previous.exponents);
    if(status)return status;
    SaveBlockExponents(bits,config.channels,config.lfe,state.rematrix.any!=0,coupling,state.exponents);
    state.allocation.firstLeak=coupling.firstLeak;
    status=UnpackBitAllocation(bits,{config.block,config.channels,config.snrStrategy,config.frameCoarseSnr,config.frameFineSnr,
        config.lfe,coupling.ordinary.coupling,config.allocationParameterSyntax,config.fastGainSyntax,config.conversionSnrSyntax},state.allocation);
    coupling.firstLeak=state.allocation.firstLeak;
    if(status)return status;
    state.minimumSnr=MinimumSnr(config.channels,config.lfe,coupling.ordinary.coupling,state.allocation);
    if(config.deltaSyntax) {
        status=UnpackDeltaAllocation(bits,config.block,config.channels,coupling.ordinary.coupling,state.delta,state.allocation);
        if(status)return status;
    }
    if(config.skipSyntax) {
        auto& skip=state.skip;skip.syntaxStart=bits.Position();skip.present=bits.Read(1)!=0;
        if(skip.present){skip.byteCount=bits.Read(9);skip.payloadOffset=bits.Position();skip.frame=bits.Bytes();bits.Skip(8*skip.byteCount);}
        skip.syntaxEnd=bits.Position()-1;
    }
    return warning;
}
}
