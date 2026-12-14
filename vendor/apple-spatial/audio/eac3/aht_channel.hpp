#pragma once
#include "ordinary_channel.hpp"
#include "aht_block_decoder.hpp"
#include "aht_exponent_analysis.hpp"

namespace MagicAapSpatial::Eac3 {
inline constexpr unsigned BlocksPerAhtFrame=6;
struct AhtChannelState {
    OrdinaryAllocationCache allocation;
    AhtExponentAnalysis analysis;
    std::array<AhtCoefficient,SpectralBins*BlocksPerAhtFrame> coefficients{};
};
// exmd_unpblkaht 0x389278. The frame loop must call this at the actual
// block boundary: dither cannot be generated for all six blocks in advance
// when other channels share the random state between those calls.
inline unsigned DecodeAhtChannelBlock(BitReader& bits,unsigned block,unsigned start,unsigned end,
    const PackedExponents& packed,const BitAllocationParameters& parameters,
    std::span<const BitAllocationDelta> deltas,int channelKind,std::int16_t dither,
    std::uint16_t& seed,AhtChannelState& state) {
    if(block>=BlocksPerAhtFrame || start>end || end>253)
        throw std::invalid_argument("Invalid AHT channel range");
    if(block) {
        for(unsigned i=start;i<end;++i)if(!state.allocation.allocation[i]) {
            auto& out=state.coefficients[block*SpectralBins+i];
            out=AhtDither(dither,seed,out.exponent);
        }
        return 0;
    }
    std::array<std::int16_t,SpectralBins> exponents{},psd{},converted{},gains{};
    auto status=unsigned(DecodePackedExponents(packed,std::span(exponents).subspan(start)));
    // Exponent expansion precedes allocation, including on malformed input.
    const auto expanded=packed.groups*3*packed.factor+unsigned(!packed.coupling);
    for(unsigned i=start;i<start+expanded;++i)state.coefficients[i].exponent=exponents[i];
    if(status)return status;
    for(unsigned b=1;b<BlocksPerAhtFrame;++b)for(unsigned i=start;i<end;++i)
        state.coefficients[b*SpectralBins+i].exponent=exponents[i];
    UpdateAhtExponentAnalysis(state.analysis,channelKind,std::span(exponents).subspan(start,end-start));
    status=unsigned(AllocateBits(parameters,int(start),int(end),exponents,
        BitAllocationTables::AhtAllocation,deltas,psd,state.allocation.masks,
        state.allocation.allocation,state.allocation.endBand));
    if(status)return status;
    PsdToExponents(std::span(psd).subspan(start,end-start),std::span(converted).subspan(start,end-start));
    for(unsigned i=start;i<end;++i)state.coefficients[i].exponent=converted[i];
    UnpackAhtGains(bits,std::span(state.allocation.allocation).subspan(start,end-start),
        std::span(gains).subspan(start,end-start));
    for(unsigned i=start;i<end;++i) {
        const auto allocation=state.allocation.allocation[i];
        if(!allocation)state.coefficients[i]=AhtDither(dither,seed,converted[i]);
        else {
            std::array<std::int16_t,BlocksPerAhtFrame> binExponents;binExponents.fill(exponents[i]);
            binExponents[0]=converted[i];std::array<AhtCoefficient,BlocksPerAhtFrame> decoded{};
            status=DecodeAhtQuantizedBin(bits,unsigned(allocation),gains[i],binExponents,decoded);
            if(status)return status;
            for(unsigned b=0;b<BlocksPerAhtFrame;++b)state.coefficients[b*SpectralBins+i]=decoded[b];
        }
    }
    return 0;
}
}
