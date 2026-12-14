#pragma once
#include <algorithm>
#include <cmath>
#include <stdexcept>

namespace MagicAapSpatial {
// AudioDSP 0x4D6E88 converts DRR with +dB/20; 0x4E2274 stores
// sqrt(1-m), sqrt(m), g*n, n. 0x36C720 identifies their dry/wet products.
// This is the ordinary blend branch, not the BCM compatibility alternatives.
struct AppleRoomGains {
    float dry,wet;
    static AppleRoomGains FromDrr(float drrDb,float blend=.5f) {
        if(!std::isfinite(drrDb)||!std::isfinite(blend)||blend<0||blend>1)
            throw std::invalid_argument("Invalid room DRR or blend");
        const float g=std::pow(10.f,drrDb/20.f);
        if(!std::isfinite(g)||!std::isfinite(g*g))
            throw std::invalid_argument("Room DRR outside supported numeric range");
        const float n=g==1.f?1.f:std::sqrt(1.f/(blend+(1.f-blend)*std::max(g*g,.0001f)));
        return {std::sqrt(1.f-blend)*(g*n),std::sqrt(blend)*n};
    }
};
}
