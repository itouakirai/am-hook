#pragma once
#include "ordinary_mantissa_decoder.hpp"
#include "bit_allocator.hpp"
#include "exponent_decoder.hpp"

namespace MagicAapSpatial::Eac3 {
// Ordinary channel block with freshly computed allocation. Allocation reuse,
// coupling and full-frame ordering remain responsibilities of the frame layer.
inline unsigned DecodeAllocatedOrdinaryBlock(BitReader& bits,
    const BitAllocationParameters& parameters,std::span<const BitAllocationDelta> deltas,
    std::span<std::int16_t> exponents,std::span<std::int16_t> mantissas,
    OrdinaryMantissaGroups& groups,std::int16_t ditherFlag,std::uint16_t& seed) {
    constexpr std::size_t MaxBins=253;
    const auto bins=exponents.size();
    if(bins>MaxBins || mantissas.size()!=bins || parameters.startBand!=0)
        throw std::invalid_argument("Ordinary block dimensions mismatch");
    std::array<std::int16_t,MaxBins> psd{};
    std::array<std::int16_t,MaxBins+1> allocation{};
    std::array<std::int16_t,50> masks{};
    int endBand=0;
    const auto status=AllocateBits(parameters,0,int(bins),exponents,
        BitAllocationTables::OrdinaryAllocation,deltas,psd,masks,allocation,endBand);
    if(status)return unsigned(status);
    PsdToExponents(std::span(psd).first(bins),exponents);
    return DecodeOrdinaryMantissas(bits,std::span(allocation).first(bins),
        exponents,mantissas,groups,ditherFlag,seed);
}
}
