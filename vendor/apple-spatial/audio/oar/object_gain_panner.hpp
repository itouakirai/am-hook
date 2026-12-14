#pragma once
#include "../panning/room_layout.hpp"
#include "../panning/size_panner.hpp"
#include "../oam/oam_object.hpp"
#include <bit>
#include <memory>

namespace MagicAapSpatial::AppleOar {
// Dynamic-object gain path only. Bed remapping, metadata time scheduling,
// headphone controls and final bass/dynamics processing belong to the caller.
class ObjectGainPanner {
    struct Zone {
        ApplePanner::RoomLayout room;
        std::unique_ptr<ApplePanner::PointPanner> point;
        std::unique_ptr<ApplePanner::SizePanner> size;
    };
    std::array<Zone,7> zones_;
    unsigned outputs_;
public:
    explicit ObjectGainPanner(ApplePanner::SpeakerMask speakers,bool warp=true,bool wideHeight=false)
        :outputs_(std::popcount(speakers)) {
        if(!outputs_)throw std::invalid_argument("Empty object renderer layout");
        for(unsigned zone=0;zone<zones_.size();++zone) {
            auto& value=zones_[zone];value.room=ApplePanner::BuildRoom(speakers,zone,warp,wideHeight);
            if(!value.room.dimensions || value.room.floor.empty())continue;
            value.point=std::make_unique<ApplePanner::PointPanner>(value.room.Point());
            value.size=std::make_unique<ApplePanner::SizePanner>(*value.point);
            if(zone!=0 && zone!=6 && value.room.dimensions==3) {
                if(!zones_[0].size)throw std::invalid_argument("Missing full-room size grid");
                std::vector<unsigned> mapping;
                for(auto output:value.room.outputIndices) {
                    const auto& full=zones_[0].room.outputIndices;
                    const auto found=std::find(full.begin(),full.end(),output);
                    if(found==full.end())throw std::invalid_argument("Zone speaker absent from full room");
                    mapping.push_back(unsigned(found-full.begin()));
                }
                value.size->ShareCeiling(*zones_[0].size,mapping,value.room.positions);
            }
        }
    }
    std::vector<float> Gains(const AppleOam::ObjectBlock& object,const TrimProgram& trim,bool bypass,bool bedFallback=false)const {
        std::vector<float> output(outputs_);
        if(object.inactive || object.gain==0)return output;
        const unsigned zone=ApplePanner::OamZoneToRenderer(object.zone);
        const auto& selected=zones_.at(zone);
        if(!selected.point)throw std::runtime_error("Object zone has no supported floor plane");
        Position position;
        for(unsigned i=0;i<3;++i)position[i]=float(object.position[i])/32768.f;
        if(!object.zoneFlag)position[2]=0;
        position[2]=std::max(position[2],0.f);
        float floorY=std::clamp(position[1]*(selected.room.warpFloor?2.f:1.f),0.f,1.f);
        float ceilingY=std::clamp(position[1],0.f,1.f);
        if(!bedFallback && !bypass && trim.mode==TrimProgram::Mode::Manual) {
            floorY=BalancePosition(floorY,position[2],trim.floor,trim.ceiling);
            ceilingY=BalancePosition(ceilingY,position[2],trim.floor,trim.ceiling);
            position[1]=BalancePosition(position[1],position[2],trim.floor,trim.ceiling);
        }
        auto gains=selected.point->Gains(position,floorY,ceilingY);
        if(object.renderDivergence>0 && !object.snap) {
            const float amount=std::min(float(object.renderDivergence)/32768.f,std::min(position[0],1.f-position[0]));
            auto left=position,right=position;
            left[0]=std::max(left[0]-amount,0.f);right[0]=std::min(right[0]+amount,1.f);
            gains=selected.point->Gains(left,floorY,ceilingY);
            const auto other=selected.point->Gains(right,floorY,ceilingY);
            float energy=0;
            for(unsigned i=0;i<gains.size();++i){gains[i]+=other[i];energy+=gains[i]*gains[i];}
            if(energy>0)for(auto& gain:gains)gain/=std::sqrt(energy);
        } else if(object.sizeMode && !object.snap) {
            int size=object.size[0];
            if(object.sizeMode==2)size=(object.size[0]+object.size[1]+object.size[2])/3;
            Position sized=position;sized[1]=ceilingY*position[2]+floorY*(1.f-position[2]);
            selected.size->Apply(sized,float(size)/32768.f,gains);
        } else if(object.snap) {
            const auto best=unsigned(std::max_element(gains.begin(),gains.end())-gains.begin());
            const auto speaker=selected.room.positions[best];
            const float inverseWarp=speaker[2]<.5f && selected.room.warpFloor?.5f:1.f;
            const float dx=position[0]-speaker[0],dy=std::min(position[1],inverseWarp)-speaker[1]*inverseWarp,dz=position[2]-speaker[2];
            if(dz*dz+(dx*dx+dy*dy)<.04f) {
                std::fill(gains.begin(),gains.end(),0);gains[best]=1;position=speaker;
            }
        }
        // Preserve native multiplication order before the output limiter.
        const float gain=float(object.gain)/32768.f*trim.Gain(position,bypass);
        for(unsigned i=0;i<gains.size();++i)output[selected.room.outputIndices[i]]=(gain*gains[i])*kRendererGainScale;
        return output;
    }
};
}
