#pragma once
#include "joc_pcm_reconstructor.hpp"
#include "joc_base_pcm_delay.hpp"
#include "joc_gain_history.hpp"
#include "joc_packet_classification.hpp"
#include <optional>

namespace MagicAapSpatial::AppleJoc {
enum class PcmRoute {Objects,Base};
struct RecoveredPcmFrame {
    std::vector<float> planar;
    PcmRoute route=PcmRoute::Objects;
    unsigned channels{},mode{};
};
// Six-block PCM-mode orchestration from jocd_process_one_frame. This boundary
// deliberately exposes the route: base planes must never use retained OAM
// object assignments. Metadata serialization/render transitions are separate.
class JocPcmRecovery {
    JocPcmReconstructor objects_;
    BasePcmDelay base_;
    GainHistory gains_;
    unsigned state_=0,blocks_=0,previousStatus_=0,objectChannels_=0;
    bool failed_=false;
public:
    void Reset() {
        objects_.Reset();base_.Reset();gains_=GainHistory{};
        state_=blocks_=previousStatus_=objectChannels_=0;failed_=false;
    }
    RecoveredPcmFrame Process(const PacketClassification& packet,const ParameterFrame* parameters,
            std::span<const float> base,const std::optional<std::array<GainDescriptor,6>>& gains={},
            std::optional<unsigned> parserClipGain={}) {
        if(failed_)throw std::logic_error("Reset JOC recovery after failure");
        const unsigned baseChannels=unsigned(base.size()/JocPcmReconstructor::FrameSamples);
        if((baseChannels!=6 && baseChannels!=8) || base.size()!=baseChannels*JocPcmReconstructor::FrameSamples)
            throw std::invalid_argument("JOC recovery requires six or eight base planes");
        if(packet.inputStatus!=0 && packet.inputStatus!=5 && packet.inputStatus!=6 && packet.inputStatus!=7)
            throw std::invalid_argument("Unsupported JOC packet classification");
        if(packet.inputStatus==0 && (!packet.passJoc || !parameters))
            throw std::invalid_argument("Valid JOC packet requires parameters");
        try {
            // Status 6 here is the result of the parameter parser, not a
            // transport input. Unlike status 7 it must not become absence
            // when the preceding output used the base layout.
            const bool parserFailure=packet.inputStatus==6;
            // The original resets before parsing the next present payload
            // after absence. A malformed returning payload still performs
            // this reset and must not reuse the old object layout/history.
            if(state_ && previousStatus_==5 && (packet.inputStatus==0 || parserFailure)) {
                objects_.ResetAfterAbsence();objectChannels_=0;blocks_=0;
            }
            const auto input=parserFailure?MetadataInputDecision{6,0,objectChannels_!=0,false,true,false,true}:
                SelectMetadataInput(packet.passJoc && parameters,0,packet.inputStatus,state_,1);
            // 0x3AAE1C: when metadata decoding is not entered, initial PCM
            // mode is 4. At startup this emits 1217 zero samples followed by
            // the current BED prefix. Later base-state losses select mode 1.
            const unsigned initialMode=input.CanDecode(6) && input.status!=0 && !objectChannels_?(state_?5u:4u):input.CanDecode(6)?0:4;
            const auto decision=SelectRecovery(input.status,input.reuseMetadata?6:input.status,state_,6,blocks_,initialMode);
            // Parser entry initializes code 128 before validating selector and
            // count. Later errors retain the eight-bit code already consumed.
            // The processor keeps its matrix but uses this current gain.
            if(parserFailure && objectChannels_) {
                const unsigned code=parserClipGain.value_or(128);
                objects_.UpdateRetainedClipGain(code);
                // In base mode the native processor still advances gain
                // history, although it does not run object QMF synthesis.
                if(decision.mode==1)objects_.AdvanceClipGainWithoutPcm(code);
            }
            RecoveredPcmFrame result;result.mode=decision.mode;
            if(input.status==0) {
                // 0x3AAA98..0x3AAB78 resets the processor after selected status
                // 5. The first returning frame primes it even in base mode 2.
                result.planar=objects_.Process(*parameters,base);
                objectChannels_=parameters->objectCount+1;
            } else if(decision.mode==0)result.planar=objects_.ProcessRetainedMetadata(base);
            else if(input.reuseMetadata && objectChannels_ && decision.mode==3)objects_.AdvanceMetadataLossTransition(base);
            else if(input.status==5 && state_==1 && objectChannels_)objects_.FlushAbsentMetadata(base);
            if(decision.mode>=1 && decision.mode<=4) {
                result.route=PcmRoute::Base;result.channels=baseChannels;
                result.planar.resize(base.size());base_.Read(base,baseChannels,result.planar);
            } else if(decision.mode==5) {
                // 0x3AA988 mode 5 clears every output plane. Before the first
                // valid parameter frame its object count is zero plus LFE.
                result.channels=objectChannels_?objectChannels_:1;
                result.planar.assign(result.channels*JocPcmReconstructor::FrameSamples,0.f);
            } else result.channels=objectChannels_;
            base_.Retain(base,baseChannels);
            if(gains) {
                gains_.Prepare(*gains);gains_.ApplyPlanar(result.planar,result.channels,6);gains_.Advance(6);
            }
            state_=decision.nextState;blocks_=decision.accumulatedBlocks;previousStatus_=input.status;
            return result;
        } catch(...) {failed_=true;throw;}
    }
};
}
