#pragma once
#include "../joc/joc_frame.hpp"
#include <vector>

namespace MagicAapSpatial::Eac3 {
inline constexpr unsigned SamplesPerBlock=256, HeaderBytes=7, SyncWord=0x0b77;
struct Header {
    unsigned streamType=0,substream=0,bytes=0,sampleRate=0,blocks=0,channelMode=0,bitstreamId=0;
    bool lfe=false;
    unsigned Samples()const{return blocks*SamplesPerBlock;}
};
// E-AC-3 syncinfo syntax; corroborated against FFmpeg ac3_parser.c.
// This only delimits frames. It does not decode mantissas or extract EMDF.
inline Header ParseHeader(std::span<const std::uint8_t> data) {
    if(data.size()<HeaderBytes)throw std::runtime_error("Truncated E-AC-3 sync header");
    AppleJoc::PayloadBits bits(data.first(HeaderBytes));Header header;
    if(bits.Read(16)!=SyncWord)throw std::runtime_error("Missing E-AC-3 syncword");
    header.streamType=bits.Read(2);header.substream=bits.Read(3);header.bytes=2*(bits.Read(11)+1);
    if(header.streamType==3 || header.bytes<HeaderBytes)throw std::runtime_error("Invalid E-AC-3 frame header");
    constexpr unsigned Rates[]{48000,44100,32000},Blocks[]{1,2,3,6};
    const auto rate=bits.Read(2),code=bits.Read(2);
    if(rate==3) {
        if(code==3)throw std::runtime_error("Reserved E-AC-3 sample rate");
        header.sampleRate=Rates[code]/2;header.blocks=6;
    } else {header.sampleRate=Rates[rate];header.blocks=Blocks[code];}
    header.channelMode=bits.Read(3);header.lfe=bits.Read(1)!=0;header.bitstreamId=bits.Read(5);
    if(header.bitstreamId<11 || header.bitstreamId>16)throw std::runtime_error("Frame is not supported E-AC-3");
    return header;
}
struct FrameView {
    Header header;
    std::span<const std::uint8_t> data;
    std::size_t packetOffset=0;
};
struct AuxiliaryBits {std::size_t offset=0,count=0;};
// AudioCodecs axdd_unp 0x383110, called at 0x387f08 with a pointer to
// the final CRC word and an available-bit limit. Tail order: auxiliary bits,
// 14-bit auxiliary length (if present), presence bit, reserved bit, CRC16.
// This is a bit count, not a byte count or an EMDF segment by itself.
inline std::optional<AuxiliaryBits> AuxiliaryRange(std::span<const std::uint8_t> frame,
                                                 std::size_t availableBits) {
    const auto header=ParseHeader(frame);
    if(frame.size()!=header.bytes)throw std::invalid_argument("Auxiliary inspection requires one complete syncframe");
    constexpr unsigned CrcBits=16,PresenceAndReservedBits=2,LengthBits=14;
    const auto total=frame.size()*8;
    const auto flag=total-CrcBits-PresenceAndReservedBits;
    auto bit=[&](std::size_t at){return (frame[at/8]>>(7-at%8))&1u;};
    if(!bit(flag))return {};
    const auto lengthStart=flag-LengthBits;
    unsigned length=0;for(unsigned i=0;i<LengthBits;++i)length=(length<<1)|bit(lengthStart+i);
    if(length>availableBits || length>lengthStart)
        throw std::runtime_error("Auxiliary data exceeds available frame bits");
    return AuxiliaryBits{lengthStart-length,length};
}
// Returned spans borrow the demux packet. Keep the packet alive through both
// base decoding and metadata extraction. Reject trailing junk or truncation;
// never resynchronize by searching compressed mantissas for a syncword.
inline std::vector<FrameView> SplitPacket(std::span<const std::uint8_t> packet) {
    std::vector<FrameView> frames;
    for(std::size_t offset=0;offset<packet.size();) {
        const auto remaining=packet.subspan(offset);const auto header=ParseHeader(remaining);
        if(header.bytes>remaining.size())throw std::runtime_error("Truncated E-AC-3 syncframe");
        frames.push_back({header,remaining.first(header.bytes),offset});offset+=header.bytes;
    }
    if(frames.empty())throw std::runtime_error("Empty E-AC-3 packet");
    return frames;
}
}
