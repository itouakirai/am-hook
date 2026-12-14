#pragma once
#include "aht_scalar_decoder.hpp"
#include "aht_vq_tables.hpp"

namespace MagicAapSpatial::Eac3 {
// exmd_unpblkaht 0x389278, nonzero-allocation bin paths. Dither allocation
// zero must be scheduled by block in the caller to preserve shared seed order.
inline unsigned DecodeAhtQuantizedBin(BitReader& bits,unsigned allocation,int gain,
    const std::array<std::int16_t,6>& exponents,std::array<AhtCoefficient,6>& output) {
    if(!allocation || allocation>19)return 9987;
    if(allocation>=8)return DecodeAhtScalarBin(bits,allocation,gain,exponents,output);
    const auto code=bits.Read(AhtVq::Widths[allocation]);
    const auto table=AhtVq::Table(allocation);
    std::array<std::int16_t,6> mantissas;
    std::copy_n(table.begin()+code*mantissas.size(),mantissas.size(),mantissas.begin());
    output=InverseAhtDct(mantissas,exponents);
    return 0;
}
}
