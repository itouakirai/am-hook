#pragma once
#include "../dsp/biquad.hpp"
#include <array>

namespace MagicAapSpatial {
// AudioDSP ARM64 CalculateCrossoverCoeffs (0x2300B0), order=2:
// two first-order sections per branch; second HP section has inverted gain.
// This uses w=2*pi*fc/fs, not a tan-prewarped Butterworth design.
class ScottyCrossover {
public:
    explicit ScottyCrossover(double hz) {
        const double w=2*std::numbers::pi*hz/double(Runtime::SampleRate),a=(w-2)/(w+2);
        low_.fill(Dsp::Biquad{w/(w+2),w/(w+2),0,a,0});
        high_[0]={2/(w+2),-2/(w+2),0,a,0};
        high_[1]={-2/(w+2),2/(w+2),0,a,0};
    }
    std::array<float,2> Process(float x) {
        return {low_[1].Process(low_[0].Process(x)),high_[1].Process(high_[0].Process(x))};
    }
    void Reset(){for(auto& f:low_)f.Reset();for(auto& f:high_)f.Reset();}
private:
    std::array<Dsp::Biquad,2> low_,high_;
};
}
