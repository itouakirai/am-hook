#pragma once
#include <array>
#include <cmath>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
using AllpassHistory=std::array<std::array<float,256>,4>;
// run_allpass_serialized (0x392EA0) and its four-bin NEON caller.
// order selects rotating history planes. The consumed input plane is cleared.
// This is the kernel only, not the enhanced-coupling control/scheduling stage.
inline void RunSerializedAllpass(unsigned begin,unsigned end,std::span<const float,3> coefficients,
        const std::array<unsigned,4>& order,AllpassHistory& input,AllpassHistory& output) {
    if(begin>end || end>256)throw std::invalid_argument("Invalid allpass bin range");
    for(unsigned plane:order)if(plane>=4)throw std::invalid_argument("Invalid allpass history plane");
    const auto [current,first,second,third]=order;
    for(unsigned bin=begin;bin<end;++bin) {
        const float a=coefficients[0]*(input[first][bin]-output[third][bin]);
        const float b=std::fma(coefficients[1],input[second][bin]-output[second][bin],a);
        const float c=std::fma(coefficients[2],input[third][bin]-output[first][bin],b);
        output[current][bin]=c+input[current][bin];
        input[current][bin]=0;
    }
}
}
