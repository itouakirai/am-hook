#pragma once
#include "joc_qmf.hpp"

namespace MagicAapSpatial::AppleJoc {
// Valid-frame matrix scheduling from 0x3aa988, with interval configuration
// from processor_open 0x38f714. Error/concealment states are not handled here.
class MatrixSchedule {
    ParameterFrame frame_{};
    std::array<ParameterMatrix,MaxObjects> previous_{};
    std::array<bool,MaxObjects> previousActive_{};
    unsigned slot_=FrameSlots,channels_=0;
public:
    void Reset(){frame_={};previous_={};previousActive_={};slot_=FrameSlots;channels_=0;}
    void Begin(const ParameterFrame& frame) {
        if(slot_!=FrameSlots)throw std::logic_error("Unconsumed JOC parameter frame");
        if((frame.downmixChannels!=5 && frame.downmixChannels!=7) || frame.objectCount>MaxObjects)
            throw std::invalid_argument("Invalid JOC frame dimensions");
        for(unsigned i=0;i<frame.objectCount;++i) {
            const auto& o=frame.objects[i];if(!o.active)continue;
            if(o.updateCount<1 || o.updateCount>MaxUpdates)throw std::invalid_argument("Invalid JOC update count");
            if(o.explicitPositions && (o.positions[0]>=FrameSlots || (o.updateCount==2 &&
                (o.positions[1]>=FrameSlots || o.positions[1]<=o.positions[0]))))
                throw std::invalid_argument("Invalid JOC update positions");
        }
        if(channels_ && channels_!=frame.downmixChannels)
            throw std::logic_error("Reset JOC schedule before changing downmix layout");
        channels_=frame.downmixChannels;frame_=frame;slot_=0;
    }
    void Process(std::span<const QmfSlot> downmix,std::span<QmfSlot> objects) {
        if(slot_>=FrameSlots)throw std::logic_error("JOC schedule has no active frame");
        if(downmix.size()!=channels_ || objects.size()!=frame_.objectCount)
            throw std::invalid_argument("JOC scheduled channel count mismatch");
        for(unsigned i=0;i<objects.size();++i) {
            const auto& o=frame_.objects[i];
            if(!o.active){objects[i]={};continue;}
            if(o.explicitPositions) {
                const auto& selected=slot_<o.positions[0] && previousActive_[i]?previous_[i]:
                    o.matrix[o.updateCount==2 && slot_>=o.positions[1]?1:0];
                objects[i]=UpmixSlot(downmix,selected);
            } else {
                const unsigned interval=FrameSlots/o.updateCount,threshold=interval-1;
                const float step=float(1.0/double(interval));
                if(slot_<threshold && previousActive_[i])
                    objects[i]=UpmixInterpolatedSlot(downmix,previous_[i],o.matrix[0],step*float(slot_+1));
                else if(slot_<=threshold)objects[i]=UpmixSlot(downmix,o.matrix[0]);
                else if(slot_>2*threshold)objects[i]=UpmixSlot(downmix,o.matrix[1]);
                else objects[i]=UpmixInterpolatedSlot(downmix,o.matrix[0],o.matrix[1],step*float(slot_-threshold));
            }
        }
        if(++slot_==FrameSlots)for(unsigned i=0;i<MaxObjects;++i) {
            previousActive_[i]=i<frame_.objectCount && frame_.objects[i].active;
            if(previousActive_[i])previous_[i]=frame_.objects[i].matrix[frame_.objects[i].updateCount-1];
        }
    }
    void BeginRetained() {
        if(!channels_ || slot_!=FrameSlots)throw std::logic_error("No completed JOC matrix to retain");
        // Parser operating states 2/3 select the saved final matrix directly
        // for every slot. Replaying interpolation between identical matrices
        // can still round differently, and replaying two updates is incorrect.
        for(unsigned i=0;i<frame_.objectCount;++i) {
            auto& object=frame_.objects[i];object.active=previousActive_[i];
            object.explicitPositions=true;object.updateCount=1;object.positions[0]=0;
            object.matrix[0]=previous_[i];
        }
        slot_=0;
    }
    unsigned RemainingSlots()const{return FrameSlots-slot_;}
    void UpdateRetainedClipGain(unsigned code) {
        if(code>255 || slot_!=FrameSlots)throw std::logic_error("Invalid retained JOC clip gain update");
        frame_.field8=code;
    }
    const ParameterFrame& RetainedFrame()const {
        if(!channels_ || slot_!=FrameSlots)throw std::logic_error("No completed JOC metadata frame to retain");
        return frame_;
    }
};
}
