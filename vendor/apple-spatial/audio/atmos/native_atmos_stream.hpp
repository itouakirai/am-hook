#pragma once
#include "native_atmos_playback.hpp"
#include "../eac3/decoder_gain_policy.hpp"
#include "../eac3/eac3_frames.hpp"

namespace MagicAapSpatial::AppleAtmos {
// Live input has temporary starvation, not EOF. Collect across MF samples and
// decode a group only once the following independent frame establishes its end.
class NativeAtmosStream {
    class Decoder:public NativeTimeSlicePcmDecoder {
        bool started_=false;
    public:
        using NativeTimeSlicePcmDecoder::NativeTimeSlicePcmDecoder;
        DecodedBaseFrame DecodeCollected(std::span<const std::uint8_t> bytes,
                                        std::span<const std::size_t> sizes,bool recover) {
            auto frame=NativeTimeSlicePcmDecoder::DecodeCollected(bytes,sizes,recover);
            // Adapter admission policy: do not replace ordinary DD+ with
            // silent object output. Recovery applies after verified startup.
            if(!started_ && (!frame.hasParameters || !frame.hasObjects))
                throw std::runtime_error("Live Atmos requires verified JOC and object metadata at startup");
            started_=true;return frame;
        }
    };
    class Feed final:public CompressedFrameSource {
    public:
        std::vector<std::uint8_t> bytes;
        std::vector<std::size_t> sizes;
        bool Next(std::vector<std::uint8_t>& out)override {
            if(bytes.empty())throw std::logic_error("Live Atmos group unavailable");
            out=std::move(bytes);bytes.clear();return true;
        }
        std::span<const std::size_t> FrameSizes()const override{return sizes;}
    };
    Eac3::TimeSliceCollector collector_;
    Feed* feed_;
    AtmosSpeakerPlaybackDecoder decoder_;
    unsigned discard_=JocDecoderDelay;
    bool drained_=false;
    std::vector<float> Render() {
        auto slice=collector_.Take();
        if(!slice.valid || !slice.programs[0].independent)
            throw std::runtime_error("Live Atmos group has no independent frame");
        feed_->sizes.clear();
        const auto append=[&](const Eac3::EncodedSubstreamFrame& frame) {
            if(!frame.coherent)throw std::runtime_error("Incoherent live Atmos group");
            feed_->sizes.push_back(frame.bytes.size());
            feed_->bytes.insert(feed_->bytes.end(),frame.bytes.begin(),frame.bytes.end());
        };
        append(*slice.programs[0].independent);
        if(slice.programs[0].dependent[0])append(*slice.programs[0].dependent[0]);
        constexpr unsigned FrameSamples=1536,Channels=12;
        const auto skipped=std::min(discard_,FrameSamples);discard_-=skipped;
        std::vector<float> pcm((FrameSamples-skipped)*Channels);
        const auto read=decoder_.Read(pcm);
        if(read.failed)throw std::runtime_error(decoder_.Error());
        if(read.end || read.frames!=FrameSamples-skipped)
            throw std::runtime_error("Incomplete live Atmos render");
        return pcm;
    }
public:
    void Inspect(AppleOar::MixInspector* inspector){decoder_.Inspect(inspector);}
    explicit NativeAtmosStream(Eac3::DecoderGainControl gain=Eac3::DecoderGainPolicy{}.control)
        :feed_(new Feed),decoder_(
            std::make_unique<DecodedJocSignalSource<Decoder,true,true>>(
                std::unique_ptr<CompressedFrameSource>(feed_),gain),
            DecoderRenderConfiguration(Atmos714),{1,2,3,4,5,6,33,34,13,15,52,54},
            {0,JocDecoderDelay},false) {}
    std::vector<float> Push(std::span<const std::uint8_t> bytes) {
        if(drained_)throw std::logic_error("Live Atmos input after drain");
        Eac3::EncodedSubstreamFrame frame;
        frame.bytes.assign(bytes.begin(),bytes.end());
        frame.headerValid=Eac3::VerifyFrameCrc(bytes);
        if(frame.headerValid) {
            const auto h=Eac3::ParseHeader(bytes);
            if(h.bytes!=bytes.size() || h.streamType>1 || h.substream ||
                h.sampleRate!=48000 || h.Samples()!=1536)
                throw std::runtime_error("Unsupported live Atmos frame");
            frame.identity=Eac3::EncodedSubstreamFrame::Identity{
                std::uint16_t(h.streamType),std::uint16_t(h.substream)};
            frame.sampleRate=h.sampleRate;frame.blocks=6;
        }
        if(collector_.Push(std::move(frame))!=Eac3::TimeSliceHistory::Ok)
            throw std::runtime_error("Unidentified live Atmos frame");
        return collector_.Ready()?Render():std::vector<float>{};
    }
    std::vector<float> Drain() {
        if(drained_)return {};
        drained_=true;
        return collector_.Finish()?Render():std::vector<float>{};
    }
};
}
