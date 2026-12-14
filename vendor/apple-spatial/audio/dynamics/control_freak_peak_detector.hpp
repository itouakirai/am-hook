#pragma once
#include "../../src/runtime_config.hpp"
#include "../assets_io/apple_asset.hpp"
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <optional>
#include <span>
#include <vector>
namespace MagicAapSpatial {
// 0x519174 + polyphase interpolation 0x37CA38 / 0x4F60A0.
// Coefficients copied exactly from AudioDSP 0x5A94E4 (48 floats).
class AppleLimiterPeak48 {
    static constexpr std::size_t OversamplingPhases=4, TapsPerPhase=12;
    static constexpr float InterpolatedPeakGain=1.0824305f;
public:
    explicit AppleLimiterPeak48(bool truePeak=true):truePeak_(truePeak) {}
    void Reset() {left_.fill(0);right_.fill(0);cursor_=0;}
    float Process(float left,float right) {
        const float original=std::max(std::abs(left),std::abs(right));
        if(!truePeak_)return original;
        left_[cursor_]=left;right_[cursor_]=right;
        float peak=0;
        for(std::size_t phase=0;phase<OversamplingPhases;++phase) {
            float l=0,r=0;
            for(std::size_t k=0;k<TapsPerPhase;++k) {
                const auto i=(cursor_+TapsPerPhase-k)%TapsPerPhase;
                l+=taps_[phase+OversamplingPhases*k]*left_[i];r+=taps_[phase+OversamplingPhases*k]*right_[i];
            }
            peak=std::max({peak,std::abs(l),std::abs(r)});
        }
        cursor_=(cursor_+1)%TapsPerPhase;
        return std::max(original,peak*InterpolatedPeakGain);
    }
private:
    bool truePeak_;
    std::size_t cursor_=0;
    std::array<float,TapsPerPhase> left_{},right_{};
    static constexpr std::array<float,OversamplingPhases*TapsPerPhase> taps_{
        .001708984375f,-.0291748046875f,-.0189208984375f,-.00830078125f,
        .010986328125f,.029296875f,.0330810546875f,.014892578125f,
        -.0196533203125f,-.0517578125f,-.0582275390625f,-.026611328125f,
        .033203125f,.089111328125f,.1015625f,.047607421875f,
        -.0594482421875f,-.16650390625f,-.2003173828125f,-.102294921875f,
        .1373291015625f,.465087890625f,.77978515625f,.97216796875f,
        .97216796875f,.77978515625f,.465087890625f,.1373291015625f,
        -.102294921875f,-.2003173828125f,-.16650390625f,-.0594482421875f,
        .047607421875f,.1015625f,.089111328125f,.033203125f,
        -.026611328125f,-.0582275390625f,-.0517578125f,-.0196533203125f,
        .014892578125f,.0330810546875f,.029296875f,.010986328125f,
        -.00830078125f,-.0189208984375f,-.0291748046875f,.001708984375f};
};


}
