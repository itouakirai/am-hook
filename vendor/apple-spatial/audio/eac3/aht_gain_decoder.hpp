#pragma once
#include "bit_reader.hpp"
#include <algorithm>
#include <array>

namespace MagicAapSpatial::Eac3 {
// ddp_udc_int_unpgaqgains 0x39a204. Spans represent the selected bin range.
// Skipped bins consume no gain bits and do not reset the grouped-code state.
inline void UnpackAhtGains(BitReader& bits,std::span<const std::int16_t> allocation,
    std::span<std::int16_t> output) {
    if(output.size()!=allocation.size())throw std::invalid_argument("AHT gain dimensions mismatch");
    const unsigned mode=bits.Read(2);
    unsigned grouped=0,remaining=0;
    constexpr std::array<std::int16_t,3> gains{1,2,4};
    for(std::size_t i=0;i<allocation.size();++i) {
        const int maximum=mode==1?11:16;
        if(!mode || allocation[i]<8 || allocation[i]>maximum) {output[i]=-1;continue;}
        if(mode<3)output[i]=bits.Read(1)?(mode==1?2:4):1;
        else {
            if(!remaining) {grouped=std::min(bits.Read(5),26u);remaining=3;}
            // Native ungrp3 consumes the most significant base-three digit first.
            const unsigned divisor=remaining==3?9:remaining==2?3:1;
            output[i]=gains[(grouped/divisor)%3];
            --remaining;
        }
    }
}
}
