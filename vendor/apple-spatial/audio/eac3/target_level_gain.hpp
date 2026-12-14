#pragma once
#include "decoder_gain.hpp"
#include "exp2_float.hpp"
#include <span>
namespace MagicAapSpatial::Eac3 {
enum class TargetLevelMode : unsigned { Off,Minus31,Minus23,Minus20 };
// ACDDPAtmosDecoder::UpdateLinearGain 0x60B8C and SetProperty's pptl/ptlc
// (and private ^ptl/^tlc) branches. This is separate from per-block drcd_setup.
struct TargetLevelGain {
    bool enabled=false;
    float targetDb=-31.0f,linear=1.0f;
    void Update(const DecoderGainControl& control) {
        if(!enabled)return; // Disabling preserves the cached gain.
        const bool rf=control.mode>=3 && control.mode<=7 && control.suppress!=1;
        const float shifted=targetDb+(rf?20.0f:31.0f);
        linear=Exp2Float(shifted/6.02f);
    }
    void SetLevel(float db,const DecoderGainControl& control,bool privateProperty=false) {
        // Reject nonfinite caller input explicitly rather than copying the
        // native setter's unordered-NaN acceptance into the portable API.
        if(!std::isfinite(db) || db < -31.0f || db > (privateProperty?-9.0f:-20.0f))
            throw std::invalid_argument("Target level outside property range");
        targetDb=db;enabled=true;Update(control);
    }
    void SetMode(TargetLevelMode mode,const DecoderGainControl& control) {
        if(unsigned(mode)>3)throw std::invalid_argument("Invalid target level mode");
        enabled=mode!=TargetLevelMode::Off;
        if(enabled)targetDb=mode==TargetLevelMode::Minus31?-31.0f:mode==TargetLevelMode::Minus23?-23.0f:-20.0f;
        Update(control);
    }
    // ProduceOutputBufferList applies vDSP_vsmul after decoder output, with
    // no clipping. Do not move this gain into BED or the JOC downmix input.
    void Apply(std::span<float> pcm)const {
        if(enabled && linear!=1.0f)for(float& value:pcm)value*=linear;
    }
};
}
