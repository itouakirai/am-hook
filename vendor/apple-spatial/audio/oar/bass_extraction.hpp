#pragma once
#include <array>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::AppleOar {
// Native kernel consumes the first four floats of each six-word table entry.
// Additional scale/type words belong to routing setup; this is not a
// conventional biquad and those fields must not become feedback coefficients.
using BassCoefficients=std::array<float,4>;
class BassExtraction {
    std::array<float,4> state_{};
    static float Step(float input,const BassCoefficients& c,float& s0,float& s1) {
        const float old0=s0,old1=s1;
        const float result=input*c[0]+old0;
        s0=old1+(input*c[1]+old0*c[3]);
        s1=input*c[2]+old1*c[3];
        return result;
    }
public:
    void Reset(){state_={};}
    // 0x5f4514: add low output to the shared bass bus, overwrite high output,
    // and advance bass gain AFTER using it for each sample. One state/object.
    float Process(std::span<const float> input,std::span<float> bass,std::span<float> high,
                  const BassCoefficients& lowFilter,const BassCoefficients& highFilter,
                  float gain,float gainStep=0) {
        if(input.size()!=bass.size() || input.size()!=high.size())
            throw std::invalid_argument("Bass extraction block sizes differ");
        for(unsigned i=0;i<input.size();++i) {
            const float sample=input[i];
            const float hp=Step(sample,highFilter,state_[2],state_[3]);
            const float lp=Step(sample,lowFilter,state_[0],state_[1]);
            bass[i]=gain*lp+bass[i];
            gain=gainStep+gain;
            high[i]=hp;
        }
        return gain;
    }
};
}
