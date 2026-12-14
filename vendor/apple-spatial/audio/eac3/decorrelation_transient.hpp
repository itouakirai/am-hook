#pragma once
#include "decorrelation_transient_table.hpp"
#include <algorithm>
#include <bit>
#include <cmath>

namespace MagicAapSpatial::Eac3 {
// bed_decfrm 0x378A14..0x378AE4, comparing current and two-block-old levels.
inline float DecorrelationTransientAmount(float current,float previous) {
    if(current<-.65625f)return 0;
    float difference=current-previous;
    if(difference<0)difference*=.5f;
    difference=std::abs(difference);
    constexpr float low=std::bit_cast<float>(0x3cc22edeu),high=std::bit_cast<float>(0x3d9ca7e2u);
    if(difference<low)return 0;
    if(difference>high)return 1;
    const float shifted=difference-low;
    const float scaled=shifted*std::bit_cast<float>(0x3f1779aeu);
    const auto fixed=static_cast<std::int64_t>(std::nearbyint(scaled*2147483648.f));
    const unsigned index=unsigned(fixed>>15);
    return std::bit_cast<float>(DecorrelationTransientTable.at(index));
}
// BED per-channel +1252/+1276: transient hold and release state. The caller
// selects adaptive mode from its verified syntax and decorrelation flags.
struct DecorrelationTransientControl {
    float amount=0;
    int hold=0;
    void Update(float detected,bool adaptive) noexcept {
        if(adaptive) {
            const float decayed=amount*std::bit_cast<float>(0x3f475f70u);
            const float held=hold>0?1.f:0.f;
            hold=hold>1?hold-1:-1;
            amount=std::max(std::max(detected,held),decayed);
        } else {
            amount=1;
            if(hold>0)--hold;
            else if(hold<0)hold=1;
        }
    }
};
}
