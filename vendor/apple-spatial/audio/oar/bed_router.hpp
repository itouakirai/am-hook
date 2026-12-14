#pragma once
#include "object_gain_panner.hpp"
#include "bed_distribution.hpp"
#include "bed_downmix_gains.hpp"

namespace MagicAapSpatial::AppleOar {
class BedRouter {
    ApplePanner::SpeakerMask speakers_;
    ObjectGainPanner fallback_;
    static void Distribute(std::vector<float>& gains,unsigned assignmentBit,unsigned assignments,ApplePanner::SpeakerMask speakers_) {
        const bool height=assignmentBit>=8 && assignmentBit<=13;
        const auto slots=HeightBedSlots(speakers_,assignments,assignmentBit+1);
        std::vector<float> tapers(gains.size());unsigned output=0,count=0;
        float energy=0;bool fractional=false;
        for(unsigned id=0;id<35;++id)if(speakers_&(ApplePanner::SpeakerMask(1)<<id)) {
            float taper=BedTaper(assignmentBit+1,assignments,id);
            if(height) {
                const unsigned first=(assignmentBit%2)?14:13;
                if(id<first || id>first+8 || (id-first)%2 || !slots[(id-first)/2])taper=0;
            }
            tapers[output++]=taper;energy+=taper*taper;
            count+=taper!=0;fractional|=taper!=0 && taper!=1;
        }
        if(height || fractional) {
            if(count==0)throw std::runtime_error("Bed distribution has no output on this asymmetric layout");
            const float norm=std::sqrt(energy);
            for(unsigned i=0;i<gains.size();++i)gains[i]=count==1?(tapers[i]!=0?1.f:0.f):tapers[i]/norm;
        }
    }
public:
    explicit BedRouter(ApplePanner::SpeakerMask speakers):speakers_(speakers),fallback_(speakers) {}
    static std::vector<float> DownmixGains(ApplePanner::SpeakerMask speakers_,unsigned channel,const AppleOam::ObjectBlock& object,
            const BedDownmixProgram& program,unsigned assignments,bool distribute) {
        if(channel>=kBedSpeaker.size())throw std::invalid_argument("Invalid CBI bed channel");
        std::vector<float> gains(std::popcount(speakers_));
        if(object.inactive || !object.gain)return gains;
        const bool height=channel>=8 && channel<=13;
        const auto slots=HeightBedSlots(speakers_,assignments,channel+1);
        const bool distributeHeight=distribute && height && std::any_of(slots.begin(),slots.end(),[](bool v){return v;});
        if(!distributeHeight)gains=BedDownmixGains(speakers_,channel,assignments,program);
        if(distribute && (!height || distributeHeight))Distribute(gains,channel,assignments,speakers_);
        const float gain=float(object.gain)/32768.f;
        for(auto& value:gains)value=(gain*value)*kRendererGainScale;
        return gains;
    }
    std::vector<float> Gains(unsigned assignmentBit,const AppleOam::ObjectBlock& object,
                             const TrimProgram& trim,bool bypass,bool distribute=false,
                             std::uint16_t assignments=0)const {
        if(assignmentBit>=kBedSpeaker.size())throw std::invalid_argument("Invalid bed assignment bit");
        const unsigned speaker=kBedSpeaker[assignmentBit];
        std::vector<float> gains(std::popcount(speakers_));
        if(object.inactive || !object.gain)return gains;
        const auto bit=ApplePanner::SpeakerMask(1)<<speaker;
        const bool height=assignmentBit>=8 && assignmentBit<=13;
        const auto slots=HeightBedSlots(speakers_,assignments,assignmentBit+1);
        const bool validHeight=std::any_of(slots.begin(),slots.end(),[](bool v){return v;});
        if((!(speakers_&bit) && !(distribute && height)) || (distribute && height && !validHeight)) {
            // Missing LFE is silent; missing other speakers fall through to
            // object panning at the canonical position, not stereo downmix.
            if(speaker==3)return gains;
            AppleOam::ObjectBlock positioned;positioned.gain=object.gain;
            const auto& canonical=ApplePanner::NativeSpeakerPositions[speaker];
            positioned.position={canonical[0],canonical[1],canonical[2]};
            if(positioned.position[2]>0)positioned.position[0]=positioned.position[0]>16384?32767:0;
            return fallback_.Gains(positioned,trim,bypass,true);
        }
        Position position;
        const auto& canonical=ApplePanner::NativeSpeakerPositions[speaker];
        for(unsigned i=0;i<3;++i)position[i]=float(canonical[i])/32768.f;
        const float trimGain=speaker==3?1.f:trim.Gain(position,bypass);
        if(speakers_&bit)gains[std::popcount(speakers_&(bit-1))]=1;
        if(distribute)Distribute(gains,assignmentBit,assignments,speakers_);
        const float gain=float(object.gain)/32768.f*trimGain;
        for(auto& value:gains)value=(gain*value)*kRendererGainScale;
        return gains;
    }
};
}
