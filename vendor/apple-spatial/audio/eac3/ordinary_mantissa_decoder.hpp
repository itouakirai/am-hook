#pragma once
#include "bit_reader.hpp"
#include "ordinary_mantissa_tables.hpp"
#include <bit>

namespace MagicAapSpatial::Eac3 {
// Packed residual groups persist across runs of different allocation values
// and across calls. Their frame/channel reset policy belongs to the caller.
struct OrdinaryMantissaGroups { std::int16_t three{},five{},eleven{}; };
inline unsigned DecodeOrdinaryMantissas(BitReader& bits,
    std::span<const std::int16_t> allocation, std::span<std::int16_t> exponents,
    std::span<std::int16_t> mantissas,OrdinaryMantissaGroups& groups,
    std::int16_t ditherFlag,std::uint16_t& seed) {
    using namespace MantissaTables;
    if(allocation.size()!=exponents.size() || allocation.size()!=mantissas.size())
        throw std::invalid_argument("Ordinary mantissa dimensions mismatch");
    for(std::size_t i=0;i<allocation.size();++i) {
        const int bap=allocation[i];
        if(bap<0 || bap>15)return 10241;
        if(bap==0) {
            if(ditherFlag==1) {
                constexpr std::uint32_t DitherMultiplier=47989; // -17547 modulo 65536
                const auto first=std::int16_t(seed*DitherMultiplier+3u);
                seed=std::uint16_t(std::uint16_t(first)*DitherMultiplier+3u);
                const auto sum=std::uint32_t(int(first)+int(std::int16_t(seed)));
                auto product=std::bit_cast<std::int32_t>(23170u*(sum>>1));
                if(product>=0x3fffffff)product=0x3fffffff;
                mantissas[i]=std::int16_t(std::uint32_t(product)>>15);
            } else {exponents[i]=24;mantissas[i]=0;}
        } else if(bap==1 || bap==2 || bap==4) {
            auto& packed=bap==1?groups.three:bap==2?groups.five:groups.eleven;
            if(std::uint16_t(packed)>15)packed=std::int16_t(packed>>4);
            else if(bap==1)packed=Ungroup3[bits.Read(5)];
            else if(bap==2)packed=Ungroup5[bits.Read(7)];
            else packed=Ungroup11[bits.Read(7)];
            const unsigned digit=unsigned(packed)&15;
            mantissas[i]=bap==1?Quantize3.at(digit):bap==2?Quantize5.at(digit):Quantize11.at(digit);
        } else if(bap==3)mantissas[i]=Quantize7[bits.Read(3)];
        else if(bap==5)mantissas[i]=Quantize15[bits.Read(4)];
        else mantissas[i]=std::int16_t(bits.Read(Widths[bap])<<(16-Widths[bap]));
    }
    return 0;
}
}
