#pragma once
#include "aht_channel.hpp"

namespace MagicAapSpatial::Eac3 {
struct SpectralChannelSyntax {
    unsigned start{},end{};
    PackedExponents packed;
    BitAllocationParameters parameters;
    std::span<const BitAllocationDelta> deltas;
    bool allocationDirty{},aht{};
    int channelKind{};
};
struct SpectralChannelState {
    AhtChannelState decoded;
    std::array<std::int16_t,SpectralBins*BlocksPerAhtFrame> exponents{},mantissas{};
};
inline unsigned UnpackSpectralChannel(BitReader& bits,unsigned block,const SpectralChannelSyntax& syntax,
    OrdinaryMantissaGroups& groups,std::int16_t dither,std::uint16_t& seed,SpectralChannelState& state) {
    if(block>=BlocksPerAhtFrame)throw std::invalid_argument("Invalid spectral block");
    if(syntax.aht)return DecodeAhtChannelBlock(bits,block,syntax.start,syntax.end,syntax.packed,
        syntax.parameters,syntax.deltas,syntax.channelKind,dither,seed,state.decoded);
    return DecodeOrdinaryChannel(bits,syntax.start,syntax.end,syntax.packed,syntax.parameters,
        syntax.deltas,syntax.allocationDirty,state.decoded.allocation,
        std::span(state.exponents).subspan(block*SpectralBins,SpectralBins),
        std::span(state.mantissas).subspan(block*SpectralBins,SpectralBins),groups,dither,seed);
}
// chnd_unpblk 0x39C6C4. Decode the channel's own bins before its shared
// coupling range. The frame caller owns grouped mantissas and random state.
inline unsigned UnpackChannelBlock(BitReader& bits,unsigned block,unsigned channel,unsigned fullBandChannels,
    bool coupled,unsigned firstCoupledChannel,const SpectralChannelSyntax& own,
    const SpectralChannelSyntax& coupling,OrdinaryMantissaGroups& groups,
    std::int16_t dither,std::uint16_t& ownSeed,std::uint16_t& couplingSeed,SpectralChannelState& output,
    SpectralChannelState& couplingOutput,OrdinaryCouplingReplay& replay) {
    auto status=UnpackSpectralChannel(bits,block,own,groups,dither,ownSeed,output);
    if(status)return status;
    if(!coupled) {
        if(channel<fullBandChannels && !coupling.aht)output.decoded.analysis.state=0;
        return 0;
    }
    if(!coupling.aht) {
        output.decoded.analysis.state=0;
        return DecodeOrdinaryCoupling(bits,channel==firstCoupledChannel,replay,
            coupling.start,coupling.end,coupling.packed,coupling.parameters,coupling.deltas,
            coupling.allocationDirty,couplingOutput.decoded.allocation,
            std::span(couplingOutput.exponents).subspan(block*SpectralBins,SpectralBins),
            std::span(couplingOutput.mantissas).subspan(block*SpectralBins,SpectralBins),groups,dither,couplingSeed);
    }
    // Native control is shared between a channel's own and coupling analysis.
    output.decoded.analysis.enabled=block==0;
    couplingOutput.decoded.analysis=output.decoded.analysis;
    if(channel==firstCoupledChannel) {
        status=UnpackSpectralChannel(bits,block,coupling,groups,dither,couplingSeed,couplingOutput);
        output.decoded.analysis=couplingOutput.decoded.analysis;
        if(status)return status;
    } else {
        std::array<std::int16_t,SpectralBins> exponents{};
        status=unsigned(DecodePackedExponents(coupling.packed,std::span(exponents).subspan(coupling.start)));
        if(status)return status;
        for(unsigned i=coupling.start;i<coupling.end;++i)
            if(!couplingOutput.decoded.allocation.allocation[i])
                couplingOutput.decoded.coefficients[block*SpectralBins+i]=AhtDither(dither,couplingSeed,exponents[i]);
    }
    output.decoded.analysis.enabled=false;
    couplingOutput.decoded.analysis=output.decoded.analysis;
    return 0;
}
}
