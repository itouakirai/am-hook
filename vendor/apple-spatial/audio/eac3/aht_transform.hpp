#pragma once
#include <array>
#include <bit>
#include <cstdint>

namespace MagicAapSpatial::Eac3 {
struct AhtCoefficient { std::int16_t exponent{},mantissa{}; };
// ddp_udc_int_inversedct 0x39a690. Integer six-block AHT transform, not
// the later audio IMDCT. Explicit unsigned accumulation preserves ARM wrap.
inline std::array<AhtCoefficient,6> InverseAhtDct(
    const std::array<std::int16_t,6>& input,const std::array<std::int16_t,6>& exponents) {
    constexpr std::int16_t kernel[6][6]{
        {8192,11190,10033,8192,5793,2998},
        {8192,8192,0,-8192,-11585,-8192},
        {8192,2998,-10033,-8192,5793,11190},
        {8192,-2998,-10033,8192,5793,-11190},
        {8192,-8192,0,8192,-11585,8192},
        {8192,-11190,10033,-8192,5793,-2998}};
    std::array<AhtCoefficient,6> output;
    for(unsigned row=0;row<6;++row) {
        std::uint32_t sum=0;
        for(unsigned column=0;column<6;++column)
            sum+=std::uint32_t(int(input[column])*int(kernel[row][column]));
        if(sum<2) {output[row]={24,0};continue;}
        const auto signedSum=std::bit_cast<std::int32_t>(sum);
        const auto half=signedSum>>1;
        const unsigned shift=unsigned(std::countl_zero(std::uint32_t(half^(signedSum>>31))))-2u;
        const auto normalized=std::uint32_t(half)<<(shift&31);
        output[row]={std::int16_t(unsigned(exponents[row]-3)+shift),std::int16_t(normalized>>15)};
    }
    return output;
}
// ddp_udc_int_ahtd_getdither 0x39a600. Updates the same bin repeatedly
// when passes>1, as native does. Seed arithmetic and output use low words.
inline AhtCoefficient AhtDither(std::int16_t passes,std::uint16_t& seed,std::int16_t exponent) {
    if(passes<=0)return {24,0};
    AhtCoefficient output{exponent,0};
    for(int pass=0;pass<passes;++pass) {
        const auto first=std::int16_t(3-17547*int(seed));
        const auto second=std::int16_t(3-17547*int(first));
        seed=std::uint16_t(second);
        const auto average=std::uint32_t(int(first)+int(second))>>1;
        output.mantissa=std::int16_t((28378u*average)>>15);
        output.exponent=std::int16_t(int(output.exponent)-1);
    }
    return output;
}
}
