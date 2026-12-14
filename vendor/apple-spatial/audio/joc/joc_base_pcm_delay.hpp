#pragma once
#include <algorithm>
#include <array>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::AppleJoc {
// jocd_process_one_frame modes 1/2/3, 0x3AFA70 and 0x3AFB68.
// mainprogram_process retains the preceding raw BED frame by swapping buffers.
// No payload clip gain or x16 synthesis scale belongs on this base route.
// Deferred DRC and the renderer's layout transition happen downstream.
class BasePcmDelay {
public:
    static constexpr unsigned FrameSamples=1536,DelaySamples=1217;
    static constexpr unsigned CurrentSamples=FrameSamples-DelaySamples,MaxChannels=8;
private:
    std::array<std::array<float,DelaySamples>,MaxChannels> tail_{};
    unsigned channels_=0;
    void Validate(std::span<const float> base,unsigned channels)const {
        if((channels!=6 && channels!=8) || base.size()!=std::size_t(channels)*FrameSamples)
            throw std::invalid_argument("Invalid JOC base delay frame");
        if(channels_ && channels_!=channels)
            throw std::logic_error("Reset JOC base delay before changing layout");
    }
public:
    void Reset()noexcept {tail_={};channels_=0;}
    // Call after every completed BED frame, including object-rendered frames.
    void Retain(std::span<const float> base,unsigned channels) {
        Validate(base,channels);
        for(unsigned c=0;c<channels;++c)
            std::copy_n(base.data()+c*FrameSamples+CurrentSamples,DelaySamples,tail_[c].begin());
        channels_=channels;
    }
    // Materialize the base route before retaining the original current frame.
    void Read(std::span<const float> base,unsigned channels,std::span<float> output)const {
        Validate(base,channels);
        if(output.size()!=base.size())throw std::invalid_argument("JOC delayed base output size");
        // Stage the current prefix first so exact in-place reads also work.
        std::array<float,CurrentSamples> prefix;
        for(unsigned c=0;c<channels;++c) {
            std::copy_n(base.data()+c*FrameSamples,CurrentSamples,prefix.begin());
            std::copy(tail_[c].begin(),tail_[c].end(),output.begin()+c*FrameSamples);
            std::copy(prefix.begin(),prefix.end(),output.begin()+c*FrameSamples+DelaySamples);
        }
    }
};
}
