#pragma once
#include "bit_reader.hpp"
#include "mantissa_remap.hpp"
#include "aht_transform.hpp"

namespace MagicAapSpatial::Eac3 {
// Scalar branch of exmd_unpblkaht 0x389278, after bit allocation and gain
// decoding. Allocation 0 (dither) and 1..7 (VQ) belong to separate branches.
inline unsigned UnpackAhtScalar(BitReader& bits,unsigned allocation,int gain,
    std::array<std::int16_t,6>& mantissas) {
    if(allocation<8 || allocation>19)return 9987;
    if(gain!=-1 && gain!=1 && gain!=2 && gain!=4)
        throw std::invalid_argument("Invalid AHT scalar gain");
    if(allocation>16 && gain!=-1)
        throw std::invalid_argument("AHT gain outside eligible allocation range");
    constexpr unsigned widths[]{3,4,5,6,7,8,9,10,11,12,14,16};
    const unsigned shift=gain==4?2:gain==2?1:0;
    const unsigned normal=widths[allocation-8]-(gain==2?1:0);
    const unsigned reduced=widths[allocation-8]-shift;
    auto read=[&](unsigned width) {return std::int16_t(bits.Read(width)<<(16-width));};
    for(auto& value:mantissas) {
        auto code=read(reduced);
        bool escape=code==INT16_MIN;
        if(escape && gain==1)return 9989;
        if(escape)code=read(normal);
        if(escape || gain==-1 || gain==1)
            value=RemapMantissa(allocation,shift,normal,code);
        else value=std::int16_t(int(code)>>shift);
    }
    return 0;
}
inline unsigned DecodeAhtScalarBin(BitReader& bits,unsigned allocation,int gain,
    const std::array<std::int16_t,6>& exponents,std::array<AhtCoefficient,6>& output) {
    std::array<std::int16_t,6> mantissas{};
    const auto status=UnpackAhtScalar(bits,allocation,gain,mantissas);
    if(!status)output=InverseAhtDct(mantissas,exponents);
    return status;
}
}
