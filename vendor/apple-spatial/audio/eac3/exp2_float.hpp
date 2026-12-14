#pragma once
#include "exp2_float_table.hpp"
#include <bit>
#include <cmath>
#include <limits>
namespace MagicAapSpatial::Eac3 {
// libsystem_m exp2f 0x1914433A0, round-to-nearest mode. Preserve the native
// binary64 reduction and explicit FMA rounding before conversion to binary32.
inline float Exp2Float(float input) {
    const auto bits=std::bit_cast<std::uint32_t>(input);
    if(((bits>>23)&255u)>=135) {
        if(!(input<0))return input*std::numeric_limits<float>::max();
        const float minimum=bits<0xff800000u?std::numeric_limits<float>::min():0.0f;
        return minimum*minimum;
    }
    constexpr double bias=0x1.8p45;
    const double x=input,rounded=x+bias,reduced=x-(rounded-bias);
    const auto word=std::bit_cast<std::uint64_t>(rounded);
    const double scale=std::bit_cast<double>(detail::Exp2FloatTable[word&127u]+(word<<45));
    const double polynomial=std::fma(std::bit_cast<double>(0x3fcebfbdff30d656ull),reduced,
        std::bit_cast<double>(0x3fe62e4453e10daeull));
    const double product=polynomial*reduced;
    return float(std::fma(product,scale,scale));
}
}
