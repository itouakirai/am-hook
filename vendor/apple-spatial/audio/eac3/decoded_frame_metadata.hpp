#pragma once
#include "eac3_pcm_decoder.hpp"
#include "frame_metadata.hpp"

namespace MagicAapSpatial::AppleAtmos {
// Mainprogram selects the dependent EVOD when that stream is eligible, but
// the JOC format gate still uses the independent coding mode and dependent map.
inline DecodedBaseFrame DecodeNativeFrameMetadata(const Eac3::UnpackedFrame& frame,
    const AppleEmdf::ProtectionKey& key,bool recover,unsigned primaryMode,unsigned dependentMap,
    bool* suppressBaseDecorrelation=nullptr) {
    DecodedBaseFrame result;
    if(suppressBaseDecorrelation)*suppressBaseDecorrelation=false;
    if(!recover){
        result.verified=Eac3::VerifyFrameMetadata(frame,key);
        if(suppressBaseDecorrelation)*suppressBaseDecorrelation=true;
        return result;
    }
    auto inspected=Eac3::InspectFrameMetadata(frame,key);
    result.verified.metadata=std::move(inspected.metadata);
    const AppleEmdf::Payload* joc=nullptr;const AppleEmdf::Payload* oam=nullptr;
    for(const auto& payload:result.verified.metadata.payloads) {
        if(!joc && payload.id==AppleEmdf::JocParameterPayloadId)joc=&payload;
        if(!oam && payload.id==AppleEmdf::CompanionPayloadId)oam=&payload;
    }
    // check_decorrelator runs at the EVOD boundary. A protected payload 14
    // suppresses base decorrelation even if JOC syntax later rejects it.
    if(suppressBaseDecorrelation)*suppressBaseDecorrelation=inspected.status==AppleJoc::EvolutionStatus::Present && joc;
    result.packet=AppleJoc::ClassifyPacket(false,inspected.status,false,joc!=nullptr,oam!=nullptr,48000,primaryMode,dependentMap);
    result.hasParameters=result.packet.passJoc;result.hasObjects=result.packet.passCompanion;
    if(result.hasParameters) {
        try {result.verified.parameters=AppleJoc::DecodeParameterFrame(joc->data);}
        catch(const AppleJoc::ParameterError& error) {
            result.packet.inputStatus=6;result.packet.passJoc=false;result.hasParameters=false;
            result.parserClipGain=error.ClipGain();
        }
    }
    if(result.hasObjects)result.verified.objects=AppleOam::InspectObjectPayload(oam->data);
    return result;
}
}
