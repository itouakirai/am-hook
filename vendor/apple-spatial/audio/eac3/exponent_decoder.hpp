#pragma once
#include "bit_reader.hpp"
#include <algorithm>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// AudioCodecs ddp_udc_int_expd_unp 0x39b848. Strategy is the expansion
// factor 1/2/4, not the two-bit on-wire strategy code. Output excludes the
// coupling absolute exponent, but includes the ordinary channel's first bin.
enum class ExponentStatus : unsigned { Success=0, InvalidGroup=1793, InvalidStrategy=1794 };
inline ExponentStatus UnpackExponents(std::span<const std::uint8_t> bytes,
    std::size_t bitOffset,unsigned strategy,unsigned groups,bool coupling,
    std::span<std::int16_t> output) {
    if(strategy!=1 && strategy!=2 && strategy!=4)return ExponentStatus::InvalidStrategy;
    const std::size_t required=std::size_t(groups)*3*strategy+unsigned(!coupling);
    if(output.size()<required || bitOffset>bytes.size()*8 ||
       std::size_t(groups)*7+4>bytes.size()*8-bitOffset)
        throw std::invalid_argument("Truncated E-AC-3 exponents");
    BitReader bits(bytes,bitOffset);
    int exponent=int(bits.Read(4));
    std::size_t at=0;
    if(coupling)exponent*=2;else output[at++]=std::int16_t(exponent);
    auto status=ExponentStatus::Success;
    for(unsigned group=0;group<groups;++group) {
        unsigned code=bits.Read(7);
        // Native ungrp5 entries 125..127 all contain 0x444 and set error 1793.
        if(code>124) {status=ExponentStatus::InvalidGroup;code=124;}
        const unsigned deltas[]{code/25,(code/5)%5,code%5};
        for(auto delta:deltas) {
            exponent+=int(delta)-2;
            for(unsigned repeat=0;repeat<strategy;++repeat)output[at++]=std::int16_t(exponent);
        }
    }
    return status;
}
// ddp_udc_int_bta_psds2exps 0x394610. Conversion is unsigned shift and
// low-word storage; it is deliberately not a clamped exponent conversion.
inline void PsdToExponents(std::span<const std::int16_t> psd,std::span<std::int16_t> output) {
    if(output.size()!=psd.size())throw std::invalid_argument("E-AC-3 PSD dimensions mismatch");
    for(std::size_t i=0;i<psd.size();++i)
        output[i]=std::int16_t(std::uint32_t(3072-int(psd[i]))>>7);
}
}
