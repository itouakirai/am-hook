#pragma once
#include "block_exponents.hpp"
#include "ordinary_pipeline.hpp"

namespace MagicAapSpatial::Eac3 {
inline constexpr unsigned SpectralBins=256;
struct OrdinaryAllocationCache {
    std::array<std::int16_t,SpectralBins> allocation{};
    std::array<std::int16_t,50> masks{};
    int endBand{};
};
// exmd_unp 0x38843C. Exponents are expanded on every call, while allocation
// is recomputed only when the syntax or decoder's force flag requests it.
inline unsigned DecodeOrdinaryChannel(BitReader& bits,unsigned start,unsigned end,
    const PackedExponents& packed,const BitAllocationParameters& parameters,
    std::span<const BitAllocationDelta> deltas,bool allocationDirty,
    OrdinaryAllocationCache& cache,std::span<std::int16_t> exponents,
    std::span<std::int16_t> mantissas,OrdinaryMantissaGroups& groups,
    std::int16_t dither,std::uint16_t& seed) {
    if(start>end || end>253 || exponents.size()<SpectralBins || mantissas.size()<end)
        throw std::invalid_argument("Invalid ordinary channel buffers");
    auto status=unsigned(DecodePackedExponents(packed,exponents.subspan(start)));
    if(status)return status;
    if(allocationDirty) {
        std::array<std::int16_t,SpectralBins> psd{};
        status=unsigned(AllocateBits(parameters,int(start),int(end),exponents,
            BitAllocationTables::OrdinaryAllocation,deltas,psd,cache.masks,
            cache.allocation,cache.endBand));
        if(status)return status;
        PsdToExponents(std::span(psd).subspan(start,end-start),exponents.subspan(start,end-start));
    }
    if(cache.allocation[end]!=0x7fff)return 10242;
    return DecodeOrdinaryMantissas(bits,std::span(cache.allocation).subspan(start,end-start),
        exponents.subspan(start,end-start),mantissas.subspan(start,end-start),groups,dither,seed);
}
struct OrdinaryCouplingReplay {
    std::span<const std::uint8_t> bytes{};
    std::size_t bitOffset{};
    OrdinaryMantissaGroups groups{};
    bool valid{};
};
// cpld_unpexms 0x37C334. Later channels use a private reader and grouped
// mantissa snapshot. Their own dither seed still advances independently.
inline unsigned DecodeOrdinaryCoupling(BitReader& bits,bool firstChannel,
    OrdinaryCouplingReplay& replay,unsigned start,unsigned end,const PackedExponents& packed,
    const BitAllocationParameters& parameters,std::span<const BitAllocationDelta> deltas,
    bool allocationDirty,OrdinaryAllocationCache& cache,std::span<std::int16_t> exponents,
    std::span<std::int16_t> mantissas,OrdinaryMantissaGroups& groups,
    std::int16_t dither,std::uint16_t& seed) {
    if(firstChannel) {
        replay={bits.Bytes(),bits.Position(),groups,true};
        return DecodeOrdinaryChannel(bits,start,end,packed,parameters,deltas,allocationDirty,
            cache,exponents,mantissas,groups,dither,seed);
    }
    if(!replay.valid)throw std::invalid_argument("Coupling replay has no first channel");
    BitReader local(replay.bytes,replay.bitOffset);auto localGroups=replay.groups;
    return DecodeOrdinaryChannel(local,start,end,packed,parameters,deltas,allocationDirty,
        cache,exponents,mantissas,localGroups,dither,seed);
}
}
