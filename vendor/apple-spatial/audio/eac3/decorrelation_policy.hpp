#pragma once
#include "bitstream_header.hpp"
#include <cstdint>

namespace MagicAapSpatial::Eac3 {
// Initial eligibility decision in check_decorrelator 0x385F48. Output mode
// is a UDC mode code, not a channel count. The optional dependent stream
// contributes its channel map. Later metadata overrides remain separate.
inline bool DecorrelationEligible(const BitstreamHeader& input,
    std::uint16_t outputMode,std::uint16_t dependentChannelMap=0) {
    if(input.blocks!=6 || input.sampleRateCode!=0 || input.bitstreamId<11 || input.bitstreamId>16)
        return false;
    if(dependentChannelMap) {
        if(input.audioCodingMode!=7 || (dependentChannelMap!=0x1a00 && dependentChannelMap!=0x1900))
            return false;
        constexpr std::array<bool,17> modes{false,false,true,false,false,false,false,true,
            false,false,false,true,false,false,false,false,false};
        return outputMode>=modes.size() || modes[outputMode];
    }
    if(input.audioCodingMode==2)return outputMode>=2;
    if(input.audioCodingMode!=7)return false;
    constexpr std::array<bool,17> modes{false,false,true,false,false,false,false,true,
        false,false,true,true,false,false,false,false,false};
    return outputMode>=modes.size() || modes[outputMode];
}
// Second check_decorrelator pass. The marker is the low two bits of the
// first addbsi byte, not the enhanced-coupling bit in block syntax. Header
// selection uses the signed 16-bit output mode, including the -1 sentinel.
inline bool AdditionalBsiDisablesDecorrelation(unsigned inputCodingMode,
    std::uint16_t outputMode,bool dependentHeaderPresent,std::uint16_t dependentChannelMap,
    bool primaryMarker,bool dependentMarker) {
    const int mode=std::bit_cast<std::int16_t>(outputMode);
    const bool useDependent=dependentHeaderPresent && (mode>7 || mode==-1);
    const unsigned map=useDependent?dependentChannelMap:0;
    if(!(useDependent?dependentMarker:primaryMarker))return false;
    if(inputCodingMode!=7)return false;
    if(map)return map==0x1a00 && (outputMode==21 || outputMode==0xffff);
    const bool exception=mode<7 || mode==13 || mode==14 || mode==16;
    return mode==-1 || !exception;
}
inline bool HasDecorrelationAddBsiMarker(const BitstreamHeader& header) {
    if(header.additionalData.count<8)return false;
    BitReader bits(header.frame);bits.Skip(header.additionalData.start);
    return (bits.Read(8)&3u)==1;
}
// EMDF payload ID 14 overrides the base decorrelator when metadata decoding
// is enabled, suppression is off, and the selected metadata path has no error.
inline bool EmdfDisablesDecorrelation(bool metadataEnabled,bool suppressed,
    bool selectedPathError,bool hasPayload14) {
    return metadataEnabled && !suppressed && !selectedPathError && hasPayload14;
}
}
