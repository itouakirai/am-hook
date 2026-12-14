#pragma once
#include "frame_syntax.hpp"

namespace MagicAapSpatial::Eac3 {
struct HeaderBitRange { std::size_t start{},count{}; };
struct BitstreamHeader {
    unsigned streamType{},substream{},frameWords{},sampleRateCode{},blockCode{},blocks{},audioCodingMode{},channels{},programs{},bitstreamId{};
    bool lfe{},channelMapPresent{},mixingMetadata{},informationMetadata{};
    unsigned channelMap{},preferredDownmix{};
    std::array<unsigned,2> dialogue{},compression{},programScale{},panDirection{},panReserved{};
    std::array<bool,2> compressionPresent{},programScalePresent{},panPresent{},productionPresent{};
    std::array<unsigned,2> productionMixLevel{},productionRoom{},productionConverter{};
    unsigned centerLtRt{4},centerLoRo{4},surroundLtRt{4},surroundLoRo{4},lfeMixLevel{10};
    bool lfeMixPresent{},externalScalePresent{},mixConfigurationPresent{};
    unsigned externalScale{},mixDefinition{},bitstreamMode{},surroundMode{},headphoneMode{},surroundExMode{};
    bool copyright{true},original{true},sourceSampleRate{},converterSync{true},originalSizePresent{};
    unsigned originalSizeCode{};
    std::array<bool,6> blockMixPresent{};
    std::array<unsigned,6> blockMix{};
    HeaderBitRange mixDefinitionData{},additionalData{},informationSyntax{},additionalSyntax{};
    std::span<const std::uint8_t> frame{};
};
// E-AC-3 BSI syntax consumed by bsid_unp 0x3A621C. Extended mix payload is
// retained as a bit range for downstream interpretation, never discarded.
// This entry point is deliberately E-AC-3 only; AC-3 has different syntax.
inline unsigned UnpackBitstreamHeader(BitReader& bits,BitstreamHeader& h) {
    h={};h.frame=bits.Bytes();
    if(bits.Read(16)!=0x0b77)return 1537;
    h.streamType=bits.Read(2);h.substream=bits.Read(3);h.frameWords=bits.Read(11)+1;
    h.sampleRateCode=bits.Read(2);if(h.sampleRateCode==3)return 1541;
    h.blockCode=bits.Read(2);h.blocks=std::array<unsigned,4>{1,2,3,6}[h.blockCode];
    h.audioCodingMode=bits.Read(3);h.lfe=bits.Read(1)!=0;
    h.channels=std::array<unsigned,8>{2,1,2,3,3,4,4,5}[h.audioCodingMode];
    h.programs=h.audioCodingMode?1:2;h.bitstreamId=bits.Read(5);
    if(h.bitstreamId<11 || h.bitstreamId>16)return 1540;
    for(unsigned p=0;p<h.programs;++p) {
        h.dialogue[p]=bits.Read(5);h.compressionPresent[p]=bits.Read(1)!=0;
        if(h.compressionPresent[p])h.compression[p]=bits.Read(8)<<8;
    }
    if(h.streamType==1) {
        h.channelMapPresent=bits.Read(1)!=0;
        if(h.channelMapPresent)h.channelMap=bits.Read(16);
        else h.channelMap=std::array<unsigned,8>{0xa000,0x4000,0xa000,0xe000,0xb000,0xf000,0xb800,0xf800}[h.audioCodingMode]|unsigned(h.lfe);
    }
    h.mixingMetadata=bits.Read(1)!=0;
    if(h.mixingMetadata) {
        if(h.audioCodingMode>=3) {
            h.preferredDownmix=bits.Read(2);
            if(h.audioCodingMode&1){h.centerLtRt=bits.Read(3);h.centerLoRo=bits.Read(3);}
            if(h.audioCodingMode&4){h.surroundLtRt=std::max(3u,bits.Read(3));h.surroundLoRo=std::max(3u,bits.Read(3));}
        }
        if(h.lfe){h.lfeMixPresent=bits.Read(1)!=0;if(h.lfeMixPresent)h.lfeMixLevel=bits.Read(5);}
        if(h.streamType==0) {
            for(unsigned p=0;p<h.programs;++p){h.programScalePresent[p]=bits.Read(1)!=0;h.programScale[p]=h.programScalePresent[p]?bits.Read(6):51;}
            h.externalScalePresent=bits.Read(1)!=0;h.externalScale=h.externalScalePresent?bits.Read(6):51;
            h.mixDefinition=bits.Read(2);
            const unsigned count=h.mixDefinition==1?5:h.mixDefinition==2?12:h.mixDefinition==3?(bits.Read(5)+2)*8:0;
            h.mixDefinitionData={bits.Position(),count};bits.Skip(count);
            if(h.audioCodingMode<2)for(unsigned p=0;p<h.programs;++p) {
                h.panPresent[p]=bits.Read(1)!=0;if(h.panPresent[p]){h.panDirection[p]=bits.Read(8);h.panReserved[p]=bits.Read(6);}
            }
            h.mixConfigurationPresent=bits.Read(1)!=0;
            if(h.mixConfigurationPresent)for(unsigned b=0;b<h.blocks;++b) {
                h.blockMixPresent[b]=h.blocks==1 || bits.Read(1)!=0;
                if(h.blockMixPresent[b])h.blockMix[b]=bits.Read(5);
            }
        }
    }
    h.informationSyntax.start=bits.Position();
    h.informationMetadata=bits.Read(1)!=0;
    if(h.informationMetadata) {
        h.bitstreamMode=bits.Read(3);h.copyright=bits.Read(1)!=0;h.original=bits.Read(1)!=0;
        if(h.audioCodingMode==2){h.surroundMode=bits.Read(2);h.headphoneMode=bits.Read(2);}
        if(h.audioCodingMode>=6)h.surroundExMode=bits.Read(2);
        for(unsigned p=0;p<h.programs;++p) {
            h.productionPresent[p]=bits.Read(1)!=0;
            if(h.productionPresent[p]){h.productionMixLevel[p]=bits.Read(5);h.productionRoom[p]=bits.Read(2);h.productionConverter[p]=bits.Read(1);}
        }
        h.sourceSampleRate=bits.Read(1)!=0;
    }
    h.informationSyntax.count=bits.Position()-h.informationSyntax.start;
    if(!h.streamType && h.blocks!=6)h.converterSync=bits.Read(1)!=0;
    if(h.streamType==2) {
        h.originalSizePresent=h.blocks==6 || bits.Read(1)!=0;
        if(h.originalSizePresent)h.originalSizeCode=bits.Read(6);
    }
    h.additionalSyntax.start=bits.Position();
    if(bits.Read(1)){const unsigned count=(bits.Read(6)+1)*8;h.additionalData={bits.Position(),count};bits.Skip(count);}
    h.additionalSyntax.count=bits.Position()-h.additionalSyntax.start;
    return 0;
}
inline FrameSyntaxConfig MakeFrameSyntaxConfig(const BitstreamHeader& h) {
    return {h.blocks,h.channels,h.audioCodingMode,h.streamType,h.frameWords,h.lfe};
}
}
