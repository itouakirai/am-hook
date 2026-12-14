#pragma once
#include "oam_object.hpp"
#include <optional>
#include <deque>
#include <cstdint>

namespace MagicAapSpatial::AppleOam {
inline constexpr unsigned kUpdateSampleUnit=32;
struct TimedUpdate {
    unsigned block=0,sample=0,rampSamples=0,remainingSamples=0;
    bool rampActive=false;
};
// AudioCodecs get_update_sample/get_update_for_sample/get_ramp_length_remaining
// (0x5f8ce8..0x5f8e9c). Sample is relative to this metadata packet, not PCM EOF.
inline std::optional<TimedUpdate> UpdateForSample(const ObjectElement& element,unsigned sample) {
    std::optional<TimedUpdate> result;
    for(unsigned i=0;i<element.timing.size();++i) {
        const auto& timing=element.timing[i];
        const unsigned update=element.offset+kUpdateSampleUnit*timing.offsetCode;
        if(update>sample)break;
        const unsigned elapsed=sample-update;
        result=TimedUpdate{i,update,timing.rampSamples,
            elapsed<=timing.rampSamples?timing.rampSamples-elapsed:0,
            elapsed<=timing.rampSamples};
    }
    return result;
}
// oamd_framer uses a bounded, ordered packet queue with a configurable history
// origin (10240 in the traced OAR caller). All arithmetic here is uint32 like
// the original routine. Packet-relative times are not audio frame indices.
class MetadataQueue {
    struct Packet {std::uint32_t timestamp;InspectedObjects objects;std::uint64_t serial;};
    std::deque<Packet> packets_;
    unsigned capacity_;
    std::uint32_t origin_;
    std::uint64_t nextSerial_=0;
public:
    // The pointer is borrowed until the next queue mutation. Serial/block
    // identify a metadata transition even when the packet-relative time repeats.
    struct Selection {const InspectedObjects* objects;TimedUpdate update;std::uint64_t serial;};
    explicit MetadataQueue(unsigned capacity,std::uint32_t origin=10240)
        :capacity_(capacity),origin_(origin) {
        if(!capacity)throw std::invalid_argument("Empty OAM packet capacity");
    }
    void Reset(){packets_.clear();nextSerial_=0;}
    void Add(InspectedObjects objects,std::uint32_t offset) {
        const auto timestamp=offset+origin_-1;
        while(!packets_.empty() && timestamp<=packets_.back().timestamp)packets_.pop_back();
        if(packets_.size()==capacity_)packets_.pop_front();
        packets_.push_back({timestamp,std::move(objects),nextSerial_++});
    }
    void Progress(std::uint32_t samples) {
        while(!packets_.empty() && packets_.front().timestamp<samples)packets_.pop_front();
        for(auto& packet:packets_)packet.timestamp-=samples;
    }
    std::optional<Selection> At(std::uint32_t sample,std::uint32_t maximumAge)const {
        const auto time=origin_+sample-1;
        auto candidate=packets_.size();
        while(candidate && packets_[candidate-1].timestamp>time)--candidate;
        if(!candidate || time-packets_[candidate-1].timestamp>maximumAge)return std::nullopt;
        // Native get_metadata walks older packets when the newest packet has
        // no applicable object update yet, even after maximumAge selection.
        while(candidate) {
            const auto& packet=packets_[--candidate];
            const auto update=UpdateForSample(packet.objects.element,time-packet.timestamp);
            if(update)return Selection{&packet.objects,*update,packet.serial};
        }
        return std::nullopt;
    }
    std::size_t Size()const{return packets_.size();}
};
}
