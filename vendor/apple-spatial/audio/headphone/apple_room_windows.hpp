#pragma once
#include <algorithm>
#include <cmath>
#include <numbers>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial {
// AudioDSP 0xFF868 fallback (no ERSpatializer split override), and
// libAudioDSPCore 0x2B13823E0. Preparation only. Retain the original time
// origin: Apple's late bus restores the cropped start with an explicit delay
// (0x8A620), subtracting block latency when its FFT path has that latency.
struct AppleRoomWindows {
    std::size_t split, overlap;
    static AppleRoomWindows Fallback(std::size_t earlyLength, std::size_t lateLength) {
        if (!earlyLength || !lateLength) throw std::invalid_argument("Empty room IR");
        return {earlyLength, lateLength>earlyLength?std::min(earlyLength,std::size_t(100)):0};
    }
    void Early(std::span<float> taps) const {
        if(taps.size()!=split || overlap>split) throw std::invalid_argument("Early room window bounds");
        for(std::size_t i=0;i<overlap;++i) taps[split-overlap+i]*=Rise(overlap-1-i);
    }
    void Late(std::span<float> taps) const {
        if(overlap>split || split-overlap>taps.size()) throw std::invalid_argument("Late room window bounds");
        const auto start=split-overlap;
        std::fill_n(taps.begin(),start,0.f);
        for(std::size_t i=0;i<overlap && start+i<taps.size();++i) taps[start+i]*=Rise(i);
    }
private:
    float Rise(std::size_t i) const {
        return float(.5-.5*std::cos(std::numbers::pi*double(i+1)/double(overlap+1)));
    }
};
}
