#pragma once
#include "../joc/joc_frame.hpp"
#include <limits>
#include <vector>

namespace MagicAapSpatial::AppleEmdf {
using AppleJoc::PayloadBits;
// mainprogram_process passes payload 14 to jocd_process_one_frame as its
// parameter input and independently passes payload 11 as the companion input.
inline constexpr std::uint64_t JocParameterPayloadId=14,CompanionPayloadId=11;
// AudioCodecs read_variable_bits.11476, 0x603ee0. The caller's existing
// value (escape sentinel) is added, not replaced.
inline std::uint64_t Variable(PayloadBits& bits,unsigned width,std::uint64_t initial=0) {
    if(width<1 || width>32)throw std::invalid_argument("Invalid EMDF variable width");
    constexpr auto Max=std::numeric_limits<std::uint64_t>::max();
    std::uint64_t accumulated=0;
    for(unsigned consumed=0;;consumed+=width) {
        const auto part=bits.Read(width);const bool more=bits.Read(1)!=0;
        if(part>Max-accumulated)throw std::runtime_error("EMDF variable overflow");
        accumulated+=part;
        if(!more) {
            if(initial>Max-accumulated)throw std::runtime_error("EMDF variable overflow");
            return initial+accumulated;
        }
        const auto radix=std::uint64_t(1)<<width;
        if(consumed+width>=64 || accumulated>(Max-radix)/radix)
            throw std::runtime_error("EMDF variable overflow");
        accumulated=accumulated*radix+radix;
    }
}
struct Payload {
    std::uint64_t id=0;
    std::optional<std::uint64_t> sampleOffset,duration,group;
    std::optional<unsigned> codecData;
    unsigned flags=0,field5=0,field2=0;
    std::vector<std::uint8_t> data;
};
struct Container {
    std::uint64_t version=0,keyId=0;
    std::vector<Payload> payloads;
    std::array<std::vector<std::uint8_t>,2> protection;
    std::size_t consumedBits=0;
    std::size_t protectionBitOffset=0;
    // Parsing protection bytes is not integrity verification. Callers must
    // verify them against the associated base frame before live decoding.
};
struct Segment {
    std::size_t bitOffset=0,byteCount=0;
};
// evod_process 0x3b1f40 concatenates byte counts from decoder-designated
// segments. A segment can start at any bit offset within the base frame.
// The caller must supply validated skip/auxiliary boundaries from decoding;
// this routine must not infer them by scanning compressed mantissas.
inline std::vector<std::uint8_t> AssembleSegments(std::span<const std::uint8_t> frame,
                                                std::span<const Segment> segments) {
    constexpr std::size_t MaxAssembledBytes=3066; // native scratch [4096,7162)
    std::size_t total=0;
    for(const auto& segment:segments) {
        if(segment.byteCount>MaxAssembledBytes-total)
            throw std::runtime_error("EMDF segment buffer overflow");
        if(segment.bitOffset/8>frame.size() ||
           (segment.bitOffset/8==frame.size() && segment.bitOffset%8) ||
           segment.byteCount>frame.size()-segment.bitOffset/8 ||
           (segment.bitOffset%8 && segment.byteCount==frame.size()-segment.bitOffset/8 && segment.byteCount))
            throw std::runtime_error("EMDF segment lies outside frame");
        total+=segment.byteCount;
    }
    std::vector<std::uint8_t> assembled;assembled.reserve(total);
    for(const auto& segment:segments) {
        const auto offset=segment.bitOffset/8;
        const auto shift=unsigned(segment.bitOffset%8);
        for(std::size_t i=0;i<segment.byteCount;++i) {
            unsigned value=unsigned(frame[offset+i])<<shift;
            if(shift)value|=unsigned(frame[offset+i+1])>>(8-shift);
            assembled.push_back(std::uint8_t(value));
        }
    }
    return assembled;
}
struct EnvelopeView {
    std::span<const std::uint8_t> body;
    std::size_t offset=0;
};
// Search only the assembled designated bytes. Native evod stops at the first
// syncword; a malformed first envelope must not be skipped for a later one.
inline std::optional<EnvelopeView> FindEnvelope(std::span<const std::uint8_t> assembled) {
    constexpr unsigned Sync=0x5838,MaxBodyBytes=0x2552;
    for(std::size_t i=1;i<assembled.size();++i) {
        if((unsigned(assembled[i-1])<<8|assembled[i])!=Sync)continue;
        const auto start=i-1;
        if(assembled.size()-start<4)throw std::runtime_error("Truncated EMDF envelope header");
        const auto length=(unsigned(assembled[start+2])<<8)|assembled[start+3];
        if(!length || length>MaxBodyBytes || length>assembled.size()-start-4)
            throw std::runtime_error("Invalid EMDF envelope length");
        return EnvelopeView{assembled.subspan(start+4,length),start};
    }
    return std::nullopt;
}
// 0x39fb10 / 0x39f6f8: expects the already-extracted container body,
// after the 0x5838 syncword and two-byte length, not arbitrary frame bytes.
inline Container Parse(std::span<const std::uint8_t> body) {
    PayloadBits bits(body);Container result;
    result.version=bits.Read(2);
    if(result.version==3)result.version=Variable(bits,2,result.version);
    if(result.version)throw std::runtime_error("Unsupported EMDF version");
    result.keyId=bits.Read(3);if(result.keyId==7)result.keyId=Variable(bits,3,result.keyId);
    constexpr std::size_t MaxPayloads=50; // Native evod frame storage.
    for(;;) {
        auto id=std::uint64_t(bits.Read(5));if(id==31)id=Variable(bits,5,id);
        if(!id)break;
        if(result.payloads.size()==MaxPayloads)throw std::runtime_error("Too many EMDF payloads");
        Payload payload;payload.id=id;
        if(bits.Read(1))payload.sampleOffset=Variable(bits,11);
        if(bits.Read(1))payload.duration=Variable(bits,11);
        if(bits.Read(1))payload.group=Variable(bits,2);
        if(bits.Read(1))payload.codecData=bits.Read(8);
        if(bits.Read(1))payload.flags|=1;
        else {
            bool extra=payload.sampleOffset.has_value();
            if(!extra && bits.Read(1)) {
                payload.flags|=8;
                if(bits.Read(1))payload.flags|=2;
                if(bits.Read(1))payload.flags|=4;
                extra=true;
            }
            if(extra){payload.field5=bits.Read(5);payload.field2=bits.Read(2);}
        }
        const auto length=Variable(bits,8);
        if(length>bits.Remaining()/8)throw std::runtime_error("Truncated EMDF payload data");
        payload.data.reserve(std::size_t(length));
        for(std::uint64_t i=0;i<length;++i)payload.data.push_back(std::uint8_t(bits.Read(8)));
        result.payloads.push_back(std::move(payload));
    }
    constexpr std::array<unsigned,4> ProtectionSizes{0,1,4,16}; // 0x91a720
    const std::array<unsigned,2> sizes{ProtectionSizes[bits.Read(2)],ProtectionSizes[bits.Read(2)]};
    result.protectionBitOffset=bits.Position();
    for(unsigned i=0;i<2;++i)for(unsigned j=0;j<sizes[i];++j)
        result.protection[i].push_back(std::uint8_t(bits.Read(8)));
    result.consumedBits=bits.Position();return result;
}
struct UnverifiedJoc {
    Container container;
    std::optional<AppleJoc::ParameterFrame> parameters;
};
// Inspection boundary only: preserve the container and protection material
// for verification; do not hand these unverified parameters to live playback.
inline std::optional<UnverifiedJoc> InspectSegments(std::span<const std::uint8_t> baseFrame,
                                                  std::span<const Segment> segments) {
    const auto bytes=AssembleSegments(baseFrame,segments);
    const auto envelope=FindEnvelope(bytes);if(!envelope)return {};
    UnverifiedJoc result{Parse(envelope->body),{}};
    for(const auto& payload:result.container.payloads)if(payload.id==JocParameterPayloadId) {
        // Native selects the first matching ID. Preserve remaining entries.
        result.parameters=AppleJoc::DecodeParameterFrame(payload.data);break;
    }
    return result;
}
}
