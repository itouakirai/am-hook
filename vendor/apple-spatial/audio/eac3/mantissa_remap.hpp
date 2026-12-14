#pragma once
#include <algorithm>
#include <array>
#include <cstdint>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// AudioCodecs ddp_udc_int_remapmant 0x39a7e4. This is the AHT mantissa
// remapping primitive, not the complete bit allocation/mantissa decoder.
inline std::int16_t RemapMantissa(unsigned allocation,unsigned gainCode,
    unsigned codeBits,std::int16_t mantissa) {
    constexpr std::array<std::array<std::int16_t,6>,9> coefficients{{
        {4681,0,-10923,16384,-4681,8192},
        {2185,0,-14043,16384,-6554,8192},
        {1057,0,-15292,16384,-7399,8192},
        {520,0,-15855,16384,-7802,8192},
        {258,0,-16124,16384,-7998,8192},
        {129,0,-16255,16384,-8096,8192},
        {64,0,-16320,16384,-8144,8192},
        {32,0,-16352,16384,-8168,8192},
        {16,0,-16368,16384,-8180,8192}}};
    if(allocation<8 || allocation>19 || gainCode>2 || codeBits<2 || codeBits>16 ||
       (gainCode && (allocation>16 || codeBits>11)))
        throw std::invalid_argument("Unsupported E-AC-3 mantissa remap parameters");
    constexpr std::array<std::int16_t,3> highAllocationScale{8,2,0};
    const int scale=allocation>16?highAllocationScale[allocation-17]:coefficients[allocation-8][gainCode*2];
    const int bias=allocation>16?0:coefficients[allocation-8][gainCode*2+1];
    int magnitude=mantissa;
    if(mantissa<0) {
        if(gainCode) magnitude=std::int16_t(std::uint16_t(mantissa)^std::uint16_t(0xffffu<<(16-codeBits)));
        else magnitude=std::int16_t(-int(mantissa));
    }
    const int product=std::min(magnitude*scale,0x3fffffff);
    int result=std::clamp(magnitude+int(std::int16_t(std::uint32_t(product)>>15)),-32768,32767);
    result=std::clamp(result+bias,-32768,32767);
    return std::int16_t(mantissa<0?-result:result);
}
}
