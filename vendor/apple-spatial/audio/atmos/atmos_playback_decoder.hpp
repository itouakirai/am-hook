#pragma once
#include "../oar/speaker_pcm_renderer.hpp"
#include "atmos_signal_source.hpp"
#include "../playback_decoder.hpp"
#include "../pcm_presentation.hpp"
#include "../eac3/target_level_gain.hpp"
#include <memory>
#include <string>

namespace MagicAapSpatial::AppleAtmos {
// Native SetProperty('prim') adds caller-supplied leading frames to decoder
// delay. InternalInitialize also calls InternalReset, applying decoder delay
// even when the caller has supplied no leading frames.
struct PresentationPriming {
    std::uint32_t leadingFrames=0,decoderDelay=0;
    std::uint64_t DiscardFrames()const{return std::uint64_t(leadingFrames)+decoderDelay;}
};
// Producer-side adapter for MediaPlayer::PlayDecoded; the device callback
// receives only final speaker PCM through the existing playback queue.
class AtmosSpeakerPlaybackDecoder final:public PlaybackDecoder {
    std::unique_ptr<SignalPcmSource> source_;
    AppleOar::SpeakerPcmRenderer renderer_;
    DecoderFormat format_;
    SignalPcmBlock block_;
    std::vector<float> planar_,interleaved_;
    std::size_t cursor_=0;
    std::uint64_t decodedFrames_=0;
    PcmPresentation presentation_;
    Eac3::TargetLevelGain targetGain_;
    bool drainLimiter_=true;
    bool ended_=false,failed_=false;
    AppleOar::MixInspector* inspector_=nullptr;
    std::string error_;
public:
    AtmosSpeakerPlaybackDecoder(std::unique_ptr<SignalPcmSource> source,AppleOar::PcmRenderConfiguration config,
                            std::vector<unsigned> labels,PresentationPriming priming={},bool drainLimiter=true,
                            Eac3::TargetLevelGain targetGain={})
        :source_(std::move(source)),renderer_(config),format_{config.bass.sampleRate,renderer_.OutputChannels(),std::move(labels)},
         planar_(std::size_t(renderer_.OutputChannels())*renderer_.BlockSamples()),
         targetGain_(targetGain),drainLimiter_(drainLimiter) {
        presentation_.Add(0,{0,priming.DiscardFrames()});
        if(!source_)throw std::invalid_argument("Atmos signal source missing");
        if(format_.channelLabels.empty())throw std::invalid_argument("Atmos speaker output needs explicit labels");
        format_.Validate();
        interleaved_.reserve(planar_.size());
    }
    DecoderFormat Format()const override{return format_;}
    void Inspect(AppleOar::MixInspector* inspector){inspector_=inspector;renderer_.Inspect(inspector);}
    const std::string& Error()const override{return error_;}
    DecoderRead Read(std::span<float> destination)noexcept override {
        std::size_t written=0;
        if(failed_)return {0,false,true};
        try {
            if(destination.empty() || destination.size()%format_.channels)
                throw std::invalid_argument("Atmos playback read must contain whole frames");
            while(written<destination.size()) {
                if(cursor_==interleaved_.size()) {
                    if(ended_)break;
                    block_={};
                    if(!source_->Next(block_)) {
                        ended_=true;
                        if(!drainLimiter_ || !renderer_.DrainLimiter(planar_))break;
                    } else {
                        for(const auto& discard:block_.discards)presentation_.Add(decodedFrames_,discard);
                        if(block_.resetRenderer)renderer_.Reset();
                        if(block_.silence) {
                            if(inspector_)inspector_->Begin(0);
                            if(block_.signals || !block_.planar.empty() || !block_.metadata.empty())
                                throw std::invalid_argument("Silenced Atmos block must not carry render input");
                            std::fill(planar_.begin(),planar_.end(),0.f);
                        } else {
                            for(auto& packet:block_.metadata)renderer_.AddMetadata(std::move(packet.objects),packet.offset);
                            renderer_.Process(block_.planar,block_.signals,planar_);
                        }
                    }
                    // ProduceOutputBufferList's optional target-level multiply
                    // follows codec rendering, rather than altering JOC input.
                    targetGain_.Apply(planar_);
                    interleaved_.clear();cursor_=0;
                    for(unsigned sample=0;sample<renderer_.BlockSamples();++sample) {
                        if(!presentation_.Keep(decodedFrames_+sample))continue;
                        for(unsigned channel=0;channel<format_.channels;++channel)
                            interleaved_.push_back(planar_[std::size_t(channel)*renderer_.BlockSamples()+sample]);
                    }
                    decodedFrames_+=renderer_.BlockSamples();
                    if(interleaved_.empty())continue;
                }
                const auto count=std::min(destination.size()-written,interleaved_.size()-cursor_);
                std::copy_n(interleaved_.data()+cursor_,count,destination.data()+written);
                cursor_+=count;written+=count;
            }
            return {written/format_.channels,ended_ && cursor_==interleaved_.size(),false};
        } catch(const std::exception& e) {failed_=true;error_=e.what();}
          catch(...) {failed_=true;error_="Unknown Atmos decoder failure";}
        return {written/format_.channels,false,true};
    }
};
}
