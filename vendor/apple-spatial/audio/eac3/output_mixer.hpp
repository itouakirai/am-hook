#pragma once
#include "output_mixer_window.hpp"
#include <cmath>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// Native channel slots used by dmxd_process: L,C,R,Ls,Rs,LFE.
inline constexpr std::array<std::array<int,6>,8> OutputChannelMap{{
    {0,2,5,-1,-1,-1},{1,5,-1,-1,-1},{0,2,5,-1,-1,-1},{0,1,2,5,-1,-1},
    {0,2,3,5,-1,-1},{0,1,2,3,5,-1},{0,2,3,4,5,-1},{0,1,2,3,4,5}}};
inline float ClipOutputSample(float value) {
    return std::fmin(value < -1.0f ? -1.0f : value,1.0f);
}
// One enabled route of dmxd_process 0x3A3670. A zero/zero route leaves
// output untouched. In direct mode the caller has selected a matching
// input/output layout and coefficients only gate which route is written.
inline bool MixPcmRoute(unsigned inputSlot,unsigned outputSlot,
    std::span<const float,256> input,std::span<float> output,
    float currentGain,float previousGain,bool direct,unsigned stride=1) {
    if(inputSlot>=6 || outputSlot>=6 || !stride || output.size()<255ull*stride+1)
        throw std::invalid_argument("Output mixer route");
    if(currentGain==0.0f && previousGain==0.0f)return false;
    if(direct) {
        for(unsigned i=0;i<256;++i)output[i*stride]=ClipOutputSample(input[i]+input[i]);
        return true;
    }
    // dnmixtabshift applies two additional bits only to LFE -> L/C/R.
    const bool lfeBoost=inputSlot==5 && outputSlot<3;
    const bool transition=currentGain!=previousGain;
    const float start=currentGain*0.5f;
    const float delta=previousGain*0.5f-start;
    for(unsigned i=0;i<256;++i) {
        float& destination=output[i*stride];
        if(transition) {
            const float windowed=delta*OutputMixerWindow[255-i];
            const float gain=start+windowed;
            const float contribution=gain*input[i];
            if(lfeBoost) {
                const float boosted=ClipOutputSample(contribution*8.0f);
                const float old=destination*0.5f;
                const float mixed=ClipOutputSample(boosted+old);
                destination=ClipOutputSample(mixed+mixed);
            } else {
                const float old=destination*0.25f;
                destination=ClipOutputSample(ClipOutputSample(contribution+old)*4.0f);
            }
        } else {
            const float contribution=currentGain*input[i];
            const float scaled=lfeBoost?ClipOutputSample(contribution*4.0f):contribution;
            const float old=destination*0.5f;
            const float mixed=ClipOutputSample(scaled+old);
            destination=ClipOutputSample(mixed+mixed);
        }
    }
    return true;
}
}
