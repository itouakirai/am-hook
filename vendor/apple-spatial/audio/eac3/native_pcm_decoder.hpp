#pragma once
#include "eac3_pcm_decoder.hpp"
#include "frame_crc.hpp"
#include "frame_metadata.hpp"
#include "frame_synthesis.hpp"
#include "decoded_frame_metadata.hpp"

namespace MagicAapSpatial::AppleAtmos {
// Native counterpart of the player's DecodedBaseFrame boundary. Controls are
// mandatory until the playback caller's final gain policy is established.
// This currently accepts the verified 5.1 JOC path only. Unsupported syntax
// fails explicitly; there is no midstream switch to another decoder.
class NativeEac3PcmDecoder {
    struct State {
        Eac3::FrameDitherState dither;
        Eac3::FrameReconstructionState reconstruction;
        Eac3::FrameSynthesisState synthesis;
        Eac3::UnpackedFrame frame;
        Eac3::ReconstructedSpectrum spectrum;
        Eac3::SynthesizedFrame pcm;
        std::array<AppleJoc::GainDescriptor,6> lastGains{};
        bool initialized=false;
        bool failed=false;
    };
    std::unique_ptr<State> state_=std::make_unique<State>();
    Eac3::DecoderGainControl controls_;
    bool gainAdjustment_;
    bool deferOutputGain_;
    void CopyPcm(DecodedBaseFrame& result)const {
        result.sampleRate=48000;result.samples=1536;result.nativeSpeakerIds={0,1,2,3,4,5};
        result.planar.resize(6*result.samples);
        constexpr std::array<unsigned,6> inputForSpeaker{0,2,1,5,3,4};
        for(unsigned speaker=0;speaker<6;++speaker) {
            auto output=std::span(result.planar).subspan(speaker*result.samples,result.samples);
            Eac3::WriteDirectPcm(state_->pcm.pcm[inputForSpeaker[speaker]],output);
            for(float value:output)if(!std::isfinite(value))throw std::runtime_error("Native E-AC-3 produced nonfinite PCM");
        }
    }
    DecodedBaseFrame Conceal(unsigned metadataStatus=5) {
        auto& s=*state_;
        if(!s.initialized)throw std::runtime_error("Cannot conceal E-AC-3 before a supported frame establishes its layout");
        // BED_open +72/+76 defaults: concealment enabled, unlimited repeat.
        // CRC input status 1 becomes FED status 2, so do not reset repeat state.
        Eac3::ConcealFrame(6,6,-1,s.synthesis,s.pcm);
        DecodedBaseFrame result;result.packet={metadataStatus,false,false};
        result.hasParameters=result.hasObjects=false;result.concealed=true;
        if(deferOutputGain_) {
            result.deferredGains=s.lastGains;
            for(auto& gain:*result.deferredGains){gain.exponent=0;gain.reserved=0;gain.mantissa=0;}
        }
        CopyPcm(result);return result;
    }
public:
    explicit NativeEac3PcmDecoder(Eac3::DecoderGainControl controls,bool gainAdjustment=false,bool deferOutputGain=false)
        :controls_(controls),gainAdjustment_(gainAdjustment),deferOutputGain_(deferOutputGain) {}
    void Reset(){state_=std::make_unique<State>();}
    DecodedBaseFrame Decode(std::span<const std::uint8_t> bytes,const AppleEmdf::ProtectionKey& key={}) {
        return DecodeImpl(bytes,key,false);
    }
    DecodedBaseFrame DecodeForPlayback(std::span<const std::uint8_t> bytes,const AppleEmdf::ProtectionKey& key={}) {
        return DecodeImpl(bytes,key,true);
    }
private:
    DecodedBaseFrame DecodeImpl(std::span<const std::uint8_t> bytes,const AppleEmdf::ProtectionKey& key,bool recover) {
        auto& s=*state_;
        if(s.failed)throw std::logic_error("Reset native E-AC-3 decoder after failure");
        try {
            if(bytes.empty() || !Eac3::VerifyFrameCrc(bytes)) {
                if(recover)return Conceal(7); // mainprogram's CRC frame-error gate.
                throw std::runtime_error("E-AC-3 frame CRC failed");
            }
            const int syntaxStatus=Eac3::UnpackFrameChannels(bytes,s.dither,s.frame);
            const auto& h=s.frame.header;
            if(h.streamType || h.substream || h.blocks!=6 || h.sampleRateCode!=0 || h.audioCodingMode!=7 || !h.lfe)
                throw std::runtime_error("Native Atmos decoder currently requires independent 48 kHz 5.1 six-block frames");
            // FED's syntax failure exit invalidates all six scheduled blocks.
            // BED retains overlap and conceals them; a later valid frame can
            // resume without resetting the stream. Negative layout warnings
            // take FED's normal completion path, not this failure exit.
            if(syntaxStatus>0) {
                if(recover && s.frame.blockStart[0]) {
                    s.synthesis.concealment.ResetRepeatCount(); // FED status 0, unlike transport/CRC loss.
                    // BED_run exports the current FED descriptor controls even
                    // on concealment. Parsed prefixes replace those controls;
                    // blocks not reached by FED retain their prior values.
                    for(unsigned b=0;b<h.blocks && s.frame.blockStart[b];++b) {
                        const auto& prefix=s.frame.blocks[b].prefix;
                        s.lastGains[b].control=std::uint32_t(prefix.dynamicRangePresent[0])|
                            (std::uint32_t(std::uint16_t(prefix.dynamicRange[0]))<<16);
                    }
                    return Conceal();
                }
                throw std::runtime_error("Native E-AC-3 frame syntax error");
            }
            auto result=DecodeNativeFrameMetadata(s.frame,key,recover,h.audioCodingMode,0);
            if(result.hasParameters && result.verified.parameters.downmixChannels!=5)
                throw std::runtime_error("Native E-AC-3/JOC downmix layout mismatch");
            Eac3::ReconstructFrameSpectrum(s.frame,s.dither,s.reconstruction,s.spectrum);
            s.synthesis.concealment.ResetRepeatCount();
            Eac3::SynthesizeFrame(s.frame,s.spectrum,controls_,gainAdjustment_,s.synthesis,s.pcm,deferOutputGain_);
            if(deferOutputGain_) {
                auto& descriptors=result.deferredGains.emplace();
                for(unsigned b=0;b<h.blocks;++b) {
                    const auto gain=s.pcm.primaryGains[b];
                    const auto& prefix=s.frame.blocks[b].prefix;
                    descriptors[b]={std::uint32_t(prefix.dynamicRangePresent[0])|(std::uint32_t(std::uint16_t(prefix.dynamicRange[0]))<<16),
                        gain.exponent,0,gain.mantissa};
                }
                s.lastGains=descriptors;
            }
            CopyPcm(result);s.initialized=true;
            return result;
        } catch(...) {s.failed=true;throw;}
    }
};
// ACDDPAtmosDecoder::Initialize sets BED+88 for JOC. Ordinary BED output
// remains independently available above for its reference tests/callers.
class NativeJocPcmDecoder final:public NativeEac3PcmDecoder {
public:
    explicit NativeJocPcmDecoder(Eac3::DecoderGainControl controls,bool gainAdjustment=false)
        :NativeEac3PcmDecoder(controls,gainAdjustment,true) {}
};
}
