#pragma once
#include "pcm_presentation.hpp"
#include <span>
namespace MagicAapSpatial::AppleAtmos {
// Container-to-decoder contract. Does not depend on JOC or the renderer.
class CompressedFrameSource {
public:
    virtual ~CompressedFrameSource()=default;
    virtual bool Next(std::vector<std::uint8_t>& syncframe)=0;
    // New directives for the most recently returned syncframe, relative to
    // its first encoded sample. A range may extend into subsequent frames.
    virtual std::span<const PresentationDiscard> Discards()const{return {};}
    // Optional lengths of separately collected frames in the returned byte
    // buffer. Preserve these across header damage; never rediscover a boundary
    // from a CRC-rejected header when the collector already knows it.
    // An empty list means this source does not provide grouping information.
    virtual std::span<const std::size_t> FrameSizes()const{return {};}
};
}
