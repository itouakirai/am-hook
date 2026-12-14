#pragma once
#include "decoded_frame_metadata.hpp"
#include "frame_crc.hpp"
#include "paired_bed_synthesis.hpp"
#include "decorrelation_policy.hpp"

namespace MagicAapSpatial::AppleAtmos {
// Deferred JOC decoder boundary for one independent frame and its optional
// dependent-zero frame. The container collector owns time-slice grouping.
class NativeTimeSlicePcmDecoder {
    struct FrontEnd {
        Eac3::FrameDitherState dither;
        Eac3::FrameReconstructionState reconstruction;
        Eac3::UnpackedFrame frame;
        Eac3::ReconstructedSpectrum spectrum;
        std::array<std::uint32_t,6> controls{};
        bool initialized=false;
    };
    struct State {
        FrontEnd independent,dependent;
        Eac3::PairedBedSynthesis bed;
        bool failed=false;
    };
    std::unique_ptr<State> state_=std::make_unique<State>();
    Eac3::DecoderGainControl controls_;
    bool adjustment_;
    static Eac3::BedFrameStatus Unpack(FrontEnd& s,std::span<const std::uint8_t> bytes,bool dependent,bool recover) {
        if(!Eac3::VerifyFrameCrc(bytes)) {
            if(!recover || !s.initialized)throw std::runtime_error("E-AC-3 transport loss before a verified layout");
            return Eac3::BedFrameStatus::TransportLoss;
        }
        const int error=Eac3::UnpackFrameChannels(bytes,s.dither,s.frame);
        const auto& h=s.frame.header;
        const bool layout=dependent?h.streamType==1 && h.audioCodingMode==6 && !h.lfe &&
            (h.channelMap==0x1804 || h.channelMap==0x1a00 || h.channelMap==0xa010):
            h.streamType==0 && h.audioCodingMode==7;
        if(!layout || h.substream || h.blocks!=6 || h.sampleRateCode)
            throw std::runtime_error("Unsupported native JOC time-slice layout");
        for(unsigned b=0;b<6;++b) {
            auto& prefix=s.frame.blocks[b].prefix;
            if(s.frame.blockStart[b])s.controls[b]=std::uint32_t(prefix.dynamicRangePresent[0])|
                (std::uint32_t(std::uint16_t(prefix.dynamicRange[0]))<<16);
            else {
                prefix.dynamicRangePresent[0]=(s.controls[b]&0xffff)!=0;
                prefix.dynamicRange[0]=std::int16_t(s.controls[b]>>16);
            }
        }
        if(error>0) {
            if(!recover || !s.initialized || !s.frame.blockStart[0])throw std::runtime_error("Native E-AC-3 frame syntax error");
            return Eac3::BedFrameStatus::SyntaxLoss;
        }
        Eac3::ReconstructFrameSpectrum(s.frame,s.dither,s.reconstruction,s.spectrum);
        s.initialized=true;return Eac3::BedFrameStatus::Decoded;
    }
    DecodedBaseFrame Run(std::span<const std::uint8_t> bytes,const AppleEmdf::ProtectionKey& key,bool recover,
            std::span<const std::size_t> frameSizes={}) {
        auto& s=*state_;
        if(s.failed)throw std::logic_error("Reset native time-slice decoder after failure");
        try {
            std::span<const std::uint8_t> independent=bytes,dependent;
            const bool hasDependent=frameSizes.size()==2;
            if(!frameSizes.empty()) {
                if(frameSizes.size()>2 || frameSizes[0]>bytes.size() ||
                   (hasDependent?frameSizes[1]!=bytes.size()-frameSizes[0]:frameSizes[0]!=bytes.size()))
                    throw std::runtime_error("Invalid collected E-AC-3 frame boundaries");
                independent=bytes.first(frameSizes[0]);
                if(hasDependent)dependent=bytes.subspan(frameSizes[0]);
            } else if(bytes.size()>=6 && bytes[0]==0x0b && bytes[1]==0x77) {
                const unsigned first=2*(1+((bytes[2]&7u)*256+bytes[3]));
                if(first<bytes.size()) {
                    if(first<6)throw std::runtime_error("Invalid E-AC-3 group boundary");
                    independent=bytes.first(first);dependent=bytes.subspan(first);
                }
            }
            const bool paired=hasDependent || !dependent.empty();
            const auto is=Unpack(s.independent,independent,false,recover);
            const auto ds=paired?Unpack(s.dependent,dependent,true,recover):Eac3::BedFrameStatus::Decoded;
            auto& selected=paired?s.dependent:s.independent;
            const auto selectedStatus=paired?ds:is;
            DecodedBaseFrame result;
            bool suppressBaseDecorrelation=false;
            if(selectedStatus==Eac3::BedFrameStatus::Decoded)
                result=DecodeNativeFrameMetadata(selected.frame,key,recover,7,paired?selected.frame.header.channelMap:0,
                    &suppressBaseDecorrelation);
            // mainprogram's combined frame-error word is nonzero if either
            // participating frame has CRC status 1. This rejects metadata
            // even when the other stream's EVOD payload would verify.
            const bool transportLoss=is==Eac3::BedFrameStatus::TransportLoss || ds==Eac3::BedFrameStatus::TransportLoss;
            if(transportLoss) {
                result.packet={7,false,false};result.hasParameters=result.hasObjects=false;
            } else if(selectedStatus!=Eac3::BedFrameStatus::Decoded) {
                result.packet={5,false,false};result.hasParameters=result.hasObjects=false;
            }
            if(result.hasParameters && result.verified.parameters.downmixChannels!=(paired?7u:5u))
                throw std::runtime_error("Native E-AC-3/JOC downmix layout mismatch");
            // Atmos's constructor selects decorrelation mode 1. Initialize
            // requests automatic/direct output (-1) on its JOC path. Mode 2's
            // additional-BSI override is therefore not part of this policy.
            Eac3::PairedDecorrelationControl decorrelation{
                Eac3::DecorrelationEligible(s.independent.frame.header,0xffff,
                    paired?s.dependent.frame.header.channelMap:0) && !suppressBaseDecorrelation,
                {s.independent.dither.analysis.state,s.dependent.dither.analysis.state}};
            auto output=s.bed.Process(s.independent.frame,s.independent.spectrum,
                paired?&s.dependent.frame:nullptr,paired?&s.dependent.spectrum:nullptr,
                controls_,adjustment_,false,is,ds,&decorrelation);
            s.independent.dither.analysis.state=decorrelation.varianceState[0];
            s.dependent.dither.analysis.state=decorrelation.varianceState[1];
            result.sampleRate=48000;result.samples=1536;result.planar=std::move(output.planar);
            result.nativeSpeakerIds.resize(output.channels);
            for(unsigned ch=0;ch<output.channels;++ch)result.nativeSpeakerIds[ch]=ch;
            auto& gains=result.deferredGains.emplace();
            for(unsigned b=0;b<6;++b)gains[b]={selected.controls[b],output.gains[b].exponent,0,output.gains[b].mantissa};
            result.concealed=is!=Eac3::BedFrameStatus::Decoded || ds!=Eac3::BedFrameStatus::Decoded;
            for(float sample:result.planar)if(!std::isfinite(sample))throw std::runtime_error("Nonfinite native paired PCM");
            return result;
        } catch(...) {s.failed=true;throw;}
    }
public:
    explicit NativeTimeSlicePcmDecoder(Eac3::DecoderGainControl controls,bool adjustment=false)
        :controls_(controls),adjustment_(adjustment) {}
    void Reset(){state_=std::make_unique<State>();}
    DecodedBaseFrame Decode(std::span<const std::uint8_t> bytes,const AppleEmdf::ProtectionKey& key={}) {
        return Run(bytes,key,false);
    }
    DecodedBaseFrame DecodeForPlayback(std::span<const std::uint8_t> bytes,const AppleEmdf::ProtectionKey& key={}) {
        return Run(bytes,key,true);
    }
    DecodedBaseFrame DecodeCollected(std::span<const std::uint8_t> bytes,std::span<const std::size_t> sizes,bool recover) {
        return Run(bytes,{},recover,sizes);
    }
};
}
