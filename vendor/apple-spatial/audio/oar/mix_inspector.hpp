#pragma once
#include "../oam/oam_object.hpp"
#include <span>
#include <cmath>
namespace MagicAapSpatial::AppleOar {
// Optional audition controls, not part of Apple's renderer algorithm.
struct MixControls {
    unsigned groups=7,muted=0;
    int solo=-1;
    bool Enabled(unsigned signal,unsigned type)const {
        return signal<32 && type<3 && (groups&(1u<<type)) && !(muted&(1u<<signal)) && (solo<0 || solo==int(signal));
    }
};
struct MixSignal {
    unsigned type=0,channel=0,active=0;
    std::array<float,3> position{},size{};
    float peak=0;
};
struct MixSnapshot {unsigned count=0;std::array<MixSignal,32> signals{};};
class MixInspector {
    std::array<float,32> gain_=[] {std::array<float,32> a;a.fill(1);return a;}();
    std::array<float,32> scratch_{};
    std::array<bool,32> initialized_{};
public:
    MixControls controls;
    MixSnapshot snapshot;
    bool metering=false;
    unsigned directionalCount=0;
    std::array<unsigned,32> sceneSlots{};
    void Begin(unsigned count){snapshot.count=std::min(count,32u);directionalCount=0;}
    std::span<const float> Filter(unsigned signal,AppleOam::SignalAssignment assignment,
                                 const AppleOam::ObjectBlock& object,std::span<const float> input) {
        if(signal>=32 || input.size()!=32)throw std::invalid_argument("Unsupported Atmos audition dimensions");
        // 浏览器界面固定将低频放在第 0 路，其余按码流顺序排列。
        const bool lfe=assignment.type==0 && (assignment.channel==3 || assignment.channel==16);
        const unsigned slot=lfe?0:++directionalCount;
        sceneSlots[signal]=slot;
        if(metering) {
            auto& s=snapshot.signals[signal];s.type=assignment.type;s.channel=assignment.channel;s.active=!object.inactive;
            for(unsigned i=0;i<3;++i){s.position[i]=float(object.position[i])/32768.f;s.size[i]=float(object.size[i])/32768.f;}
            s.peak=0;for(float value:input)s.peak=std::max(s.peak,std::abs(value));
        }
        const float target=(slot>=32 || controls.Enabled(slot,assignment.type))?1.f:0.f;
        auto& gain=gain_[signal];
        if(!initialized_[signal]){gain=target;initialized_[signal]=true;}
        if(gain==1 && target==1)return input; // Default path remains bit-identical.
        // 128-sample click-free ramp before bass extraction and speaker mixing.
        for(unsigned i=0;i<32;++i){gain+=std::clamp(target-gain,-1.f/128,1.f/128);scratch_[i]=input[i]*gain;}
        return scratch_;
    }
};
}
