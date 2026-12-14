#pragma once
#include <algorithm>
#include <cstddef>
#include <vector>

namespace MagicAapSpatial {
// Static, scene-disabled headphone route, no extra front-end latency.
// AudioDSP 0x1E5374 compensates each path against a common target;
// 0x5DA58 reports HRIR processor latency + 5 for the ordinary direct path.
struct AppleRoomAlignment {
    std::size_t target, directPadding, roomPadding;
    static AppleRoomAlignment Headphone(std::size_t hrirModelingDelay, std::size_t earlyModelingDelay) {
        const auto direct=hrirModelingDelay+5;
        const auto target=std::max(direct,earlyModelingDelay);
        return {target,target-direct,target-earlyModelingDelay};
    }
    static void Prepend(std::vector<float>& taps,std::size_t delay) {
        taps.insert(taps.begin(),delay,0.f);
    }
};
}
