#pragma once
#include "frame_unpack.hpp"
#include "../atmos/apple_atmos_frame.hpp"

namespace MagicAapSpatial::Eac3 {
// Boundaries come from this frame's native parser, without FFmpeg side data.
// Present skip payloads are concatenated in block order. Exclusions include
// absent-field flags as well as their present payloads.
template<class Consumer>
inline auto WithFrameMetadataBoundaries(const UnpackedFrame& frame,Consumer&& consume) {
    const auto& h=frame.header;
    if(h.streamType>1 || h.substream || h.blocks!=6)
        throw std::invalid_argument("Atmos metadata requires an independent or dependent six-block substream-zero frame");
    std::array<AppleEmdf::Segment,6> segments{};unsigned count=0;
    std::array<AppleEmdf::ExcludedBits,11> exclusions{};unsigned excluded=0;
    exclusions[excluded++]={0,31};
    for(auto range:{h.informationSyntax,h.additionalSyntax}) {
        if(!range.count)throw std::invalid_argument("Missing protected syntax boundary");
        exclusions[excluded++]={range.start,range.start+range.count-1};
    }
    exclusions[excluded++]={frame.syntax.skipFlagPosition,frame.syntax.skipFlagPosition};
    if(frame.syntax.skipSyntax)for(unsigned b=0;b<h.blocks;++b) {
        const auto& skip=frame.blocks[b].skip;
        if(skip.present)segments[count++]={skip.payloadOffset,skip.byteCount};
        exclusions[excluded++]={skip.syntaxStart,skip.syntaxEnd};
    }
    if(frame.finalBit<h.frame.size()*8)exclusions[excluded++]={frame.finalBit,h.frame.size()*8-1};
    return consume(h.frame,std::span(segments).first(count),std::span(exclusions).first(excluded));
}
inline AppleAtmos::VerifiedFrame VerifyFrameMetadata(const UnpackedFrame& frame,const AppleEmdf::ProtectionKey& key) {
    return WithFrameMetadataBoundaries(frame,[&](auto bytes,auto segments,auto exclusions) {
        return AppleAtmos::DecodeVerifiedFrame(bytes,segments,exclusions,{},key);
    });
}
inline AppleAtmos::ProtectedMetadata InspectFrameMetadata(const UnpackedFrame& frame,const AppleEmdf::ProtectionKey& key) {
    return WithFrameMetadataBoundaries(frame,[&](auto bytes,auto segments,auto exclusions) {
        return AppleAtmos::InspectProtectedMetadata(bytes,segments,exclusions,{},key);
    });
}
}
