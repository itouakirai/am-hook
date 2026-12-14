#pragma once
#include "bed_router.hpp"
#include "bass_routing.hpp"
#include "../oam/oam_timing.hpp"
#include "oar_limiter.hpp"
#include "isf_decoder.hpp"
#include "mix_inspector.hpp"

namespace MagicAapSpatial::AppleOar {
struct PcmRenderConfiguration {
    ApplePanner::SpeakerMask speakers=0;
    unsigned maximumSignals=0,metadataCapacity=0,maximumMetadataAge=0;
    int trimLayout=-1;
    float automaticTrimDb=0;
    bool distributeBeds=false;
    bool outputLimiter=false;
    BassRoutingPolicy bass;
};
// Signal PCM -> speaker PCM. The upstream decoder must supply OAM signal
// order and already aligned PCM; this class does not infer JOC/LFE ordering,
// demux timestamps, resample, or pretend that bed-only PCM contains objects.
class SpeakerPcmRenderer {
    PcmRenderConfiguration config_;
    unsigned outputs_;
    ObjectGainPanner objects_;
    BedRouter beds_;
    BedDownmixProgram bedDownmix_;
    IsfDecoder soundfield_;
    AppleOam::MetadataQueue metadata_;
    std::vector<SignalBassRouter> bass_;
    std::vector<std::vector<AppleObjectMix::GainState>> gains_;
    std::vector<bool> active_;
    std::optional<std::pair<std::uint64_t,unsigned>> lastUpdate_;
    std::vector<float> high_,discardBass_,targetScratch_;
    std::optional<OutputLimiter> limiter_;
    bool limiterPending_=false;
    unsigned previousRenderSignals_=0;
    MixInspector* inspector_=nullptr;
public:
    void Inspect(MixInspector* inspector){inspector_=inspector;}
    explicit SpeakerPcmRenderer(PcmRenderConfiguration config)
        :config_(config),outputs_(std::popcount(config.speakers)),objects_(config.speakers),beds_(config.speakers),
         soundfield_(config.speakers),metadata_(config.metadataCapacity),bass_(config.maximumSignals),
         gains_(config.maximumSignals,std::vector<AppleObjectMix::GainState>(outputs_)),
         active_(config.maximumSignals),
         high_(config.bass.blockSamples),discardBass_(config.bass.blockSamples),targetScratch_(outputs_) {
        config_.bass.Validate();
        if(!config.maximumSignals || !outputs_ || !config.maximumMetadataAge)
            throw std::invalid_argument("Incomplete OAR PCM configuration");
        const bool lfe=(config.speakers&(ApplePanner::SpeakerMask(1)<<3))!=0;
        const int lfeIndex=lfe?std::popcount(config.speakers&7):-1;
        if(config.bass.lfeOutput!=-1 && config.bass.lfeOutput!=lfeIndex)
            throw std::invalid_argument("OAR bass output does not identify LFE");
        if(config.outputLimiter) {
            if(config.bass.sampleRate!=48000 || config.bass.blockSamples!=32)
                throw std::invalid_argument("OAR output limiter requires 48 kHz and 32-sample blocks");
            limiter_.emplace(outputs_);
        }
    }
    void Reset() {
        metadata_.Reset();lastUpdate_.reset();
        if(limiter_)limiter_->Reset();
        limiterPending_=false;previousRenderSignals_=0;bedDownmix_={};
        for(auto& b:bass_)b.Reset();
        for(auto& signal:gains_)for(auto& gain:signal)gain={};
        std::fill(active_.begin(),active_.end(),false);
    }
    void AddMetadata(AppleOam::InspectedObjects packet,std::uint32_t offset) {
        if(packet.signals.size()>config_.maximumSignals || packet.element.objects.size()!=packet.signals.size())
            throw std::invalid_argument("OAR signal/metadata count mismatch");
        if(packet.description) {
            const auto& description=*packet.description;
            if(description.blocks!=packet.element.timing.size() || description.dialogue.size()!=packet.signals.size())
                throw std::invalid_argument("OAR description metadata dimensions mismatch");
            for(const auto& object:description.dialogue)
                if(object.size()!=description.blocks || std::any_of(object.begin(),object.end(),[](unsigned code){return code>3;}))
                    throw std::invalid_argument("OAR description metadata indication mismatch");
            // The speaker-render route retains these indications but does not
            // turn dialogue classifications into gains. Original OAR replay
            // with all four codes confirms unchanged PCM on this route.
        }
        if(packet.headphone) {
            const auto& headphone=*packet.headphone;
            if(headphone.blocks!=packet.element.timing.size() || headphone.objects.size()!=packet.signals.size())
                throw std::invalid_argument("OAR headphone metadata dimensions mismatch");
            for(const auto& object:headphone.objects) {
                if(object.size()!=headphone.blocks)
                    throw std::invalid_argument("OAR headphone metadata block count mismatch");
                // AudioCodecs stores these controls in translated offsets 40/44,
                // but omg_panner_process (0x5f6ce0) and obj_render_process
                // (0x5ec10c) do not consume them on the speaker-output route.
                // Retain them with the packet; do not invent per-object pose
                // overrides after the objects have been mixed into speakers.
                for(const auto& block:object)if(block.renderMode>3)
                    throw std::invalid_argument("Invalid OAR headphone render mode");
            }
        }
        if(packet.dimensionalTrim && packet.dimensionalTrim->bypass.size()!=packet.signals.size())
            throw std::invalid_argument("OAR trim bypass count mismatch");
        for(unsigned i=0;i<packet.signals.size();++i) {
            if(packet.signals[i].type>2)throw std::invalid_argument("Invalid OAR signal type");
            if(packet.signals[i].type==1 && (!packet.header.assignment.fieldOrder ||
                packet.header.assignment.fieldOrder>6 || packet.signals[i].channel>=
                IsfTables::Formats[packet.header.assignment.fieldOrder-1].dimensions[4]))
                throw std::invalid_argument("Invalid OAR soundfield assignment");
            if(packet.element.objects[i].size()!=packet.element.timing.size())
                throw std::invalid_argument("OAR object timing count mismatch");
        }
        metadata_.Add(std::move(packet),offset);
    }
    unsigned OutputChannels()const{return outputs_;}
    unsigned BlockSamples()const{return config_.bass.blockSamples;}
    // Release the limiter's one-block lookahead after all upstream PCM has
    // been rendered. This does not drain the decoder/QMF or bass filters.
    bool DrainLimiter(std::span<float> output) {
        if(output.size()!=std::size_t(outputs_)*BlockSamples())
            throw std::invalid_argument("OAR limiter drain dimensions mismatch");
        if(!limiterPending_)return false;
        std::fill(output.begin(),output.end(),0.f);
        limiter_->Process(output);limiterPending_=false;
        return true;
    }
    // Both arrays are planar: [signal][sample], [speaker][sample].
    // Exactly one native render block is consumed, independent of packet size.
    void Process(std::span<const float> input,unsigned signals,std::span<float> output) {
        if(inspector_)inspector_->Begin(0);
        const unsigned block=BlockSamples();
        if(signals>config_.maximumSignals || input.size()!=std::size_t(signals)*block || output.size()!=std::size_t(outputs_)*block)
            throw std::invalid_argument("OAR PCM dimensions mismatch");
        limiterPending_=limiter_.has_value();
        // Native OAR selects metadata at the center of each render block.
        const auto selected=metadata_.At(block/2,config_.maximumMetadataAge);
        if(!selected) {
            std::fill(output.begin(),output.end(),0.f);
            if(limiter_)limiter_->Process(output);
            metadata_.Progress(block);
            return;
        }
        const auto& packet=*selected->objects;
        // oar_process_safe (0x5f1ef4) bounds the render loop by metadata,
        // input PCM and configured capacity. Delayed metadata can still
        // describe the preceding layout when the PCM count has changed.
        // Unmatched planes are not assigned invented metadata or reset.
        const unsigned renderSignals=std::min(signals,unsigned(packet.signals.size()));
        if(inspector_)inspector_->Begin(renderSignals);
        const auto identity=std::pair(selected->serial,selected->update.block);
        const bool changed=!lastUpdate_ || *lastUpdate_!=identity;
        const auto trim=ConfigureTrim(packet.dimensionalTrim?&*packet.dimensionalTrim:nullptr,
            config_.trimLayout,(config_.speakers&4)!=0,config_.automaticTrimDb);
        unsigned assignments=0;for(auto bed:packet.header.assignment.beds)assignments|=bed;
        if(changed) {
            if(packet.bedMetadata)TranslateBedDownmix(*packet.bedMetadata,assignments,bedDownmix_);
            else bedDownmix_.enabled=false;
        }
        std::fill(output.begin(),output.end(),0.f);
        std::fill(discardBass_.begin(),discardBass_.end(),0.f);
        const unsigned rampBlocks=AppleObjectMix::RampBlocks(selected->update.remainingSamples,block);
        for(unsigned signal=0;signal<renderSignals;++signal) {
            const auto assignment=packet.signals[signal];
            const auto& object=packet.element.objects[signal][selected->update.block];
            const bool active=!object.inactive;
            if(changed && (signal>=previousRenderSignals_ || (active && !active_[signal]))) {
                bass_[signal].Reset();
                for(auto& gain:gains_[signal])gain={};
            }
            if(changed)active_[signal]=active;
            const bool bypass=packet.dimensionalTrim && packet.dimensionalTrim->bypass[signal];
            auto& targets=targetScratch_;
            float bassTarget=bass_[signal].Gain().target;
            const unsigned type=assignment.type==0?(bedDownmix_.enabled?11:1):
                assignment.type==1?packet.header.assignment.fieldOrder+4:2,bedId=assignment.channel+1;
            if(changed) {
                if(assignment.type==1)targets=soundfield_.RenderGains(packet.header.assignment.fieldOrder-1,
                    assignment.channel,object.gain,active,int(trim.mode),bypass,config_.automaticTrimDb,bassTarget);
                else if(type==11)targets=BedRouter::DownmixGains(config_.speakers,assignment.channel,object,bedDownmix_,assignments,config_.distributeBeds);
                else targets=assignment.type==0?beds_.Gains(assignment.channel,object,trim,bypass,config_.distributeBeds,assignments):
                        objects_.Gains(object,trim,bypass);
                if(assignment.type!=1) {
                    float energy=0;for(float gain:targets)energy+=gain*gain;
                    // ISF returns its separate trim/gain scalar above.
                    bassTarget=std::sqrt(energy);
                }
                config_.bass.PrepareSpeakerGains(targets,type,bedId);
            } else {
                // Native skips gain generation between metadata updates. A
                // returning PCM plane keeps its last computed target even if
                // its metadata changed while the plane was unavailable.
                for(unsigned speaker=0;speaker<outputs_;++speaker)targets[speaker]=gains_[signal][speaker].target;
            }
            bass_[signal].Update(bassTarget,selected->update.remainingSamples,block,
                changed && bassTarget!=bass_[signal].Gain().target);
            auto bassBus=config_.bass.lfeOutput<0?std::span<float>(discardBass_):
                output.subspan(std::size_t(config_.bass.lfeOutput)*block,block);
            auto signalInput=input.subspan(std::size_t(signal)*block,block);
            if(inspector_)signalInput=inspector_->Filter(signal,assignment,object,signalInput);
            bass_[signal].Process(config_.bass,type,bedId,signalInput,bassBus,high_);
            for(unsigned speaker=0;speaker<outputs_;++speaker) {
                auto& gain=gains_[signal][speaker];
                const bool gainChanged=changed && targets[speaker]!=gain.target;
                if(AppleObjectMix::PrepareGain(gain,targets[speaker],rampBlocks,gainChanged))
                    AppleObjectMix::Accumulate(high_,output.subspan(std::size_t(speaker)*block,block),gain);
            }
        }
        lastUpdate_=identity;previousRenderSignals_=renderSignals;
        if(limiter_)limiter_->Process(output);
        metadata_.Progress(block);
    }
};
}
