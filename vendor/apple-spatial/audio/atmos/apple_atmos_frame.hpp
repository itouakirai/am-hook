#pragma once
#include "../emdf/emdf_normalize.hpp"
#include "../emdf/emdf_protection.hpp"
#include "../oam/oam_object.hpp"
#include "../joc/joc_packet_classification.hpp"
#include <string>

namespace MagicAapSpatial::AppleAtmos {
struct VerifiedFrame {
    AppleEmdf::Container metadata;
    AppleJoc::ParameterFrame parameters;
    AppleOam::InspectedObjects objects;
};
struct ProtectedMetadata {
    AppleJoc::EvolutionStatus status=AppleJoc::EvolutionStatus::Absent;
    AppleEmdf::Container metadata;
    std::string diagnostic;
};
// Preserve EVOD's distinction between an absent envelope (1) and a rejected
// envelope (2). Neither outcome makes unverified payloads available to DSP.
// Normalization/configuration and cryptographic service failures still throw.
inline ProtectedMetadata InspectProtectedMetadata(std::span<const std::uint8_t> compressed,
        std::span<const AppleEmdf::Segment> segments,
        std::span<const AppleEmdf::ExcludedBits> bitExclusions,
        std::span<const AppleEmdf::ExcludedBytes> byteExclusions,
        const AppleEmdf::ProtectionKey& key) {
    const auto assembled=AppleEmdf::AssembleSegments(compressed,segments);
    std::optional<AppleEmdf::EnvelopeView> envelope;
    AppleEmdf::Container metadata;
    try {
        envelope=AppleEmdf::FindEnvelope(assembled);
        if(!envelope)return {};
        metadata=AppleEmdf::Parse(envelope->body);
    } catch(const std::runtime_error& e) {
        return {AppleJoc::EvolutionStatus::Rejected,{},e.what()};
    }
    const auto packed=AppleEmdf::PackProtectedBase(compressed,bitExclusions);
    const auto normalized=AppleEmdf::RemoveProtectedByteRanges(packed,byteExclusions);
    if(AppleEmdf::VerifyAtmosDecoderProtection(normalized,envelope->body,metadata,key)
            !=AppleEmdf::DecoderProtectionStatus::Accepted)
        return {AppleJoc::EvolutionStatus::Rejected,{},"Atmos frame protection failed"};
    return {AppleJoc::EvolutionStatus::Present,std::move(metadata),{}};
}
// Decoder-facing boundary: caller provides ranges obtained while decoding
// this exact base frame. No unverified parameter/OAM state reaches the caller.
// Rendering is not yet complete: objects preserves unprocessed ancillary IDs.
inline VerifiedFrame DecodeVerifiedFrame(std::span<const std::uint8_t> compressed,
        std::span<const AppleEmdf::Segment> segments,
        std::span<const AppleEmdf::ExcludedBits> bitExclusions,
        std::span<const AppleEmdf::ExcludedBytes> byteExclusions,
        const AppleEmdf::ProtectionKey& key) {
    auto inspected=InspectProtectedMetadata(compressed,segments,bitExclusions,byteExclusions,key);
    if(inspected.status!=AppleJoc::EvolutionStatus::Present)
        throw std::runtime_error(inspected.diagnostic.empty()?"Atmos EMDF envelope missing":inspected.diagnostic);
    auto metadata=std::move(inspected.metadata);
    const AppleEmdf::Payload* joc=nullptr;const AppleEmdf::Payload* oam=nullptr;
    for(const auto& payload:metadata.payloads) {
        if(!joc && payload.id==AppleEmdf::JocParameterPayloadId)joc=&payload;
        if(!oam && payload.id==AppleEmdf::CompanionPayloadId)oam=&payload;
    }
    if(!joc || !oam)throw std::runtime_error("Atmos frame is missing JOC or OAM metadata");
    auto parameters=AppleJoc::DecodeParameterFrame(joc->data);
    auto objects=AppleOam::InspectObjectPayload(oam->data);
    return {std::move(metadata),std::move(parameters),std::move(objects)};
}
}
