#pragma once
#include "aht_bin_decoder.hpp"
#include "aht_gain_decoder.hpp"
#include <array>

namespace MagicAapSpatial::Eac3 {
// exmd_unpblkaht's post-allocation schedule. The caller supplies saved
// exponents for blocks 1..5 and PSD-converted exponents for block zero.
// Output is block-major. This does not perform bit allocation or audio IMDCT.
inline unsigned DecodeAhtBlocks(BitReader& bits,std::span<const std::int16_t> allocation,
    std::span<const std::int16_t> savedExponents,std::span<const std::int16_t> convertedExponents,
    std::int16_t ditherPasses,std::uint16_t& seed,std::span<AhtCoefficient> output) {
    const auto bins=allocation.size();
    constexpr std::size_t MaxBins=253;
    if(bins>MaxBins || savedExponents.size()!=bins || convertedExponents.size()!=bins || output.size()!=bins*6)
        throw std::invalid_argument("AHT block dimensions mismatch");
    std::array<std::int16_t,MaxBins> gains{};
    UnpackAhtGains(bits,allocation,std::span(gains).first(bins));
    for(std::size_t i=0;i<bins;++i) {
        for(unsigned block=0;block<6;++block)output[block*bins+i]={savedExponents[i],0};
        output[i].exponent=convertedExponents[i];
        if(!allocation[i])output[i]=AhtDither(ditherPasses,seed,output[i].exponent);
        else {
            std::array<std::int16_t,6> exponents;exponents.fill(savedExponents[i]);
            exponents[0]=convertedExponents[i];
            std::array<AhtCoefficient,6> decoded{};
            const auto status=DecodeAhtQuantizedBin(bits,unsigned(allocation[i]),gains[i],exponents,decoded);
            if(status)return status;
            for(unsigned block=0;block<6;++block)output[block*bins+i]=decoded[block];
        }
    }
    // Native subsequent block calls only revisit zero-allocation bins.
    for(unsigned block=1;block<6;++block)for(std::size_t i=0;i<bins;++i)
        if(!allocation[i])output[block*bins+i]=AhtDither(ditherPasses,seed,output[block*bins+i].exponent);
    return 0;
}
}
