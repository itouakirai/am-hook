#pragma once
#include "atmos_signal_source.hpp"
#include "../compressed_frame_source.hpp"
#include "../joc/joc_pcm_reconstructor.hpp"
#include "../joc/joc_gain_history.hpp"
#include "../joc/joc_pcm_recovery.hpp"
#include <type_traits>
#include "../eac3/eac3_pcm_decoder.hpp"
#include <utility>

namespace MagicAapSpatial::AppleAtmos {
inline constexpr unsigned JocDecoderDelay=1473;
// evod_process adds the configured decoder latency to absent/explicit offsets.
// ACDDPAtmosDecoder selects 1473 for its JOC route (256 base + 1217 JOC).
// Offsets crossing 1536 are carried to the next packet, not clamped to EOF.
inline std::optional<std::uint32_t> CompanionOffset(const AppleEmdf::Payload& payload) {
    constexpr unsigned FrameSamples=1536;
    const auto offset=payload.sampleOffset.value_or(0);
    if(offset>=FrameSamples)return std::nullopt;
    return std::uint32_t(offset)+JocDecoderDelay;
}
// Bridges actual compressed-frame decoding to the reconstructed OAR signal
// source contract. Container discard directives are shifted into decoded time
// and applied after rendering; EOF does not fabricate additional JOC packets.
template<class Decoder,bool Recover=false,bool PreserveRenderer=false>
class DecodedJocSignalSource final:public SignalPcmSource {
    std::unique_ptr<CompressedFrameSource> source_;
    Decoder decoder_;
    std::conditional_t<Recover,AppleJoc::JocPcmRecovery,AppleJoc::JocPcmReconstructor> reconstruction_;
    AppleJoc::GainHistory gainHistory_;
    std::vector<float> pcm_;
    std::vector<TimedMetadataPacket> metadata_;
    std::vector<PresentationDiscard> discards_;
    unsigned cursor_=AppleJoc::JocPcmReconstructor::FrameSamples,signals_=0;
    bool silence_=false,resetRenderer_=false;
public:
    template<class... DecoderArguments>
    explicit DecodedJocSignalSource(std::unique_ptr<CompressedFrameSource> source,DecoderArguments&&... arguments)
        :source_(std::move(source)),decoder_(std::forward<DecoderArguments>(arguments)...) {
        if(!source_)throw std::invalid_argument("Compressed Atmos source missing");
    }
    bool Next(SignalPcmBlock& block)override {
        constexpr unsigned FrameSamples=AppleJoc::JocPcmReconstructor::FrameSamples,RenderBlock=32;
        if(cursor_==FrameSamples) {
            std::vector<std::uint8_t> bytes;
            if(!source_->Next(bytes))return false;
            discards_.assign(source_->Discards().begin(),source_->Discards().end());
            for(auto& discard:discards_) {
                if(discard.offset>std::numeric_limits<std::uint64_t>::max()-JocDecoderDelay)
                    throw std::runtime_error("Container presentation offset overflow");
                discard.offset+=JocDecoderDelay;
            }
            auto frame=[&] {
                if constexpr(requires {decoder_.DecodeCollected(bytes,source_->FrameSizes(),Recover);})
                    return decoder_.DecodeCollected(bytes,source_->FrameSizes(),Recover);
                else if constexpr(Recover)return decoder_.DecodeForPlayback(bytes);
                else return decoder_.Decode(bytes);
            }();
            auto& verified=frame.verified;
            bool baseTransition=false;
            unsigned reconstructedSignals=verified.parameters.objectCount+1;
            if constexpr(Recover) {
                auto recovered=reconstruction_.Process(frame.packet,frame.hasParameters?&verified.parameters:nullptr,
                    frame.planar,frame.deferredGains,frame.parserClipGain);
                baseTransition=recovered.route==AppleJoc::PcmRoute::Base;
                reconstructedSignals=recovered.channels;
                const bool verifiedBaseCompanion=PreserveRenderer && baseTransition
                    && frame.packet.inputStatus==5 && frame.packet.passCompanion;
                const bool verifiedParserCompanion=PreserveRenderer && frame.packet.inputStatus==6
                    && frame.packet.passCompanion && recovered.mode!=5;
                const bool silence=(!PreserveRenderer && baseTransition) || !frame.hasObjects
                    || recovered.mode==5
                    || (!baseTransition && !frame.hasParameters && !verifiedParserCompanion)
                    || (frame.packet.inputStatus!=0 && !verifiedBaseCompanion && !verifiedParserCompanion);
                // Missing OAM skips Apple's OAR call entirely. The preserve
                // option freezes queued metadata and DSP state across the gap.
                resetRenderer_=!PreserveRenderer && silence_!=silence;silence_=silence;
                pcm_=std::move(recovered.planar);
            }
            metadata_.clear();
            if(silence_) {
                // Missing/unverified companion packets cannot reach OAR.
                // BED/JOC and presentation time still advance for this frame.
                signals_=0;pcm_.clear();
            } else {
                int lfeIndex=-1;
                for(unsigned i=0;i<verified.objects.signals.size();++i) {
                    const auto signal=verified.objects.signals[i];
                    if(signal.type==0 && (signal.channel==3 || signal.channel==16)) {
                        if(lfeIndex>=0)throw std::runtime_error("Multiple OAM LFE signals unsupported by JOC source");
                        lfeIndex=int(i);
                    }
                }
                if(!baseTransition && verified.objects.signals.size()!=reconstructedSignals-1+unsigned(lfeIndex>=0))
                    throw std::runtime_error("JOC reconstructed/OAM signal count mismatch");
                if constexpr(!Recover) {
                    pcm_=reconstruction_.Process(verified.parameters,frame.planar);
                    if(frame.deferredGains) {
                        // mainprogram_process prepares BED descriptors before JOC;
                        // jocd_process_one_frame applies gain to reconstructed planes,
                        // then the caller advances history for the next packet.
                        gainHistory_.Prepare(*frame.deferredGains);
                        gainHistory_.ApplyPlanar(pcm_,verified.parameters.objectCount+1,6);
                        gainHistory_.Advance(6);
                    }
                }
                if(baseTransition) {
                    // Native PCM output mode 1 keeps the six/eight base planes in
                    // place and clears the remaining output planes. Companion
                    // LFE reordering is only performed for object output mode 0.
                    signals_=unsigned(verified.objects.signals.size());
                    if((reconstructedSignals!=6 && reconstructedSignals!=8) || signals_<reconstructedSignals ||
                       signals_>16 || pcm_.size()!=std::size_t(reconstructedSignals)*FrameSamples)
                        throw std::runtime_error("Unsupported base-to-object transition layout");
                } else signals_=AppleJoc::ReorderPlanar(pcm_,reconstructedSignals,FrameSamples,lfeIndex);
                pcm_.resize(std::size_t(signals_)*FrameSamples);
                for(const auto& payload:verified.metadata.payloads)if(payload.id==AppleEmdf::CompanionPayloadId) {
                    if(const auto offset=CompanionOffset(payload))metadata_.push_back({std::move(verified.objects),*offset});
                    break;
                }
            }
            cursor_=0;
        }
        block.silence=silence_;block.resetRenderer=cursor_==0 && resetRenderer_;
        block.signals=signals_;block.planar.resize(std::size_t(signals_)*RenderBlock);
        block.metadata=std::move(metadata_);metadata_.clear();
        block.discards=std::move(discards_);discards_.clear();
        for(unsigned signal=0;signal<signals_;++signal)
            std::copy_n(pcm_.data()+std::size_t(signal)*FrameSamples+cursor_,RenderBlock,
                        block.planar.data()+std::size_t(signal)*RenderBlock);
        cursor_+=RenderBlock;
        return true;
    }
};
using JocSignalSource=DecodedJocSignalSource<Eac3PcmDecoder>;
}
