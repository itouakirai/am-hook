#pragma once
#include "runtime_config.hpp"
#include <span>
#include <vector>
#include <stdexcept>
#include <string>

namespace MagicAapSpatial {
struct DecoderFormat {
    unsigned sampleRate=Runtime::SampleRate,channels=2;
    // CoreAudio labels in exactly the same order as the decoded PCM columns.
    // Empty means ordinary stereo, which uses the existing stereo upmixer.
    std::vector<unsigned> channelLabels;
    void Validate()const {
        if(sampleRate!=Runtime::SampleRate || channels<1 || channels>16)
            throw std::invalid_argument("Unsupported decoded PCM format");
        if(channelLabels.empty()) {
            if(channels!=2)throw std::invalid_argument("Multichannel PCM needs explicit channel labels");
        } else {
            if(channelLabels.size()!=channels)throw std::invalid_argument("Decoded channel label count mismatch");
            for(std::size_t i=0;i<channelLabels.size();++i)
                for(std::size_t j=0;j<i;++j)if(channelLabels[i]==channelLabels[j])
                    throw std::invalid_argument("Duplicate decoded channel label");
        }
    }
};
struct DecoderRead {std::size_t frames=0;bool end=false,failed=false;};
class PlaybackDecoder {
public:
    virtual ~PlaybackDecoder()=default;
    // Format remains stable for the lifetime of this decoder.
    virtual DecoderFormat Format()const=0;
    virtual const std::string& Error()const {static const std::string empty;return empty;}
    // Interleaved float PCM; buffer length is a multiple of channel count.
    // A short read is allowed; zero frames without end/failure is an error.
    // Implementations catch decoder errors here, never unwind through a device callback.
    virtual DecoderRead Read(std::span<float> destination) noexcept=0;
};
}
