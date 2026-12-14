#pragma once
#include "../dsp/allpass_comb.hpp"
#include <array>

namespace MagicAapSpatial {
// AudioDSP ARM64 0x566F34; 0x1E0F48 selects (element+channel ordinal)%25.
// Delays are samples in the current 48 kHz route, not channel labels.
class AppleRoomDecorrelation {
public:
    inline static constexpr std::array<std::array<std::size_t,3>,25> delays{{
        {2,1,1},{19,33,15},{37,30,26},{67,105,48},{148,192,26},
        {108,96,70},{229,25,147},{41,7,101},{62,42,62},{53,158,45},
        {90,7,216},{7,6,6},{134,70,61},{14,45,12},{175,67,142},
        {4,9,17},{76,84,51},{60,52,4},{76,121,128},{16,22,25},
        {133,49,42},{46,35,85},{130,46,222},{68,69,14},{175,93,17}
    }};
    AppleRoomDecorrelation(std::size_t element,std::size_t ordinal,bool enabled)
        : AppleRoomDecorrelation(delays[(element%25+ordinal%25)%25],enabled) {}
    float Process(float gainedSend) {
        if(enabled_)for(auto& f:filters_)gainedSend=f.Process(gainedSend);
        return gainedSend;
    }
    void Reset() {for(auto& f:filters_)f.Reset();}
private:
    AppleRoomDecorrelation(const std::array<std::size_t,3>& d,bool enabled)
        : filters_{Dsp::AllpassComb(d[0]),Dsp::AllpassComb(d[1]),Dsp::AllpassComb(d[2])},enabled_(enabled) {}
    // 0x299740 initializes three AllPassComb instances with coefficient .3.
    std::array<Dsp::AllpassComb,3> filters_;
    bool enabled_;
};
}
